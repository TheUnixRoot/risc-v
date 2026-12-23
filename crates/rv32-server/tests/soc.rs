//! Integración HTTP de las rutas del SoC.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use axum::http::StatusCode;
use common::{pixels, Client};
use serde_json::json;

/// Pinta el píxel (1, 0) con el número de fotograma y lo confirma cada pocos ciclos.
const FRAMES: &str = "li s0, 0x40000000\nli s1, 0x40004000\n\
    b: addi t0, t0, 1\nsw t0, 4(s0)\nli t1, 200\nw: addi t1, t1, -1\nbnez t1, w\nsw t0, 12(s1)\nj b";

#[tokio::test]
async fn bursts_and_framebuffer() {
    let c = Client::new();
    c.asm(FRAMES).await;
    let body = json!({ "max_cycles": 50_000, "fast_mode": true, "stop_on_frame_commit": true });
    let v = c.ok("/api/run-burst", body.clone()).await;
    assert_eq!(v["stop"]["reason"], "frame_commit");
    assert_eq!(v["framebuffer"]["frame_id"], 1);
    assert_eq!(v["soc"]["frame_id"], 1);
    assert_eq!(v["metrics"]["cycles"], v["cycle"]);
    let px = pixels(&v["framebuffer"]);
    assert_eq!(px.len(), 4096);
    assert_eq!((px[0], px[1], px[2]), (0, 1, 0));

    // La misma pantalla por GET, y sin píxeles si ya se tiene.
    let version = v["framebuffer"]["version"].as_str().unwrap().to_owned();
    let (s, f) = c.get("/api/soc/framebuffer").await;
    assert_eq!((s, &f["dirty"]), (StatusCode::OK, &json!(true)));
    assert_eq!(pixels(&f), px);
    let path = format!("/api/soc/framebuffer?since={version}");
    let (_, f) = c.get(&path).await;
    assert_eq!(f["dirty"], false);
    assert!(f.get("pixels").is_none());
    // Otro fotograma: vuelve a estar sucia, tanto en GET como en la ráfaga.
    let mut again = body.clone();
    again["since"] = json!(version);
    let v = c.ok("/api/run-burst", again).await;
    assert_eq!(v["framebuffer"]["dirty"], true);
    assert_eq!(pixels(&v["framebuffer"])[1], 2);
    assert_eq!(c.get(&path).await.1["dirty"], true);

    // Sin parar en fotogramas agota los ciclos pedidos, y nunca más de 100.000.
    let v = c.ok("/api/run-burst", json!({ "max_cycles": 5000 })).await;
    assert_eq!(
        (&v["cycles"], &v["stop"]["reason"]),
        (&json!(5000), &json!("max_cycles"))
    );
    let v = c
        .ok(
            "/api/run-burst",
            json!({ "cycles": 1u64 << 40, "fast_mode": true }),
        )
        .await;
    assert_eq!(v["cycles"], 100_000);
    assert!(v["framebuffer"]["frame_id"].as_u64().unwrap() > 100);
}

#[tokio::test]
async fn fast_mode_skips_history_but_not_metrics() {
    let c = Client::new();
    let d = Client::with_session("otra-sesion-de-prueba");
    let mut states = Vec::new();
    for (client, fast) in [(&c, true), (&d, false)] {
        client.asm(FRAMES).await;
        client
            .ok(
                "/api/run-burst",
                json!({ "max_cycles": 20_000, "fast_mode": fast }),
            )
            .await;
        let (_, s) = client.get("/api/state").await;
        assert_eq!(s["can_step_back"], if fast { 0 } else { 2000 });
        states.push(s);
    }
    for key in ["cycle", "registers", "metrics", "soc", "pc", "l1d"] {
        assert_eq!(states[0][key], states[1][key], "{key}");
    }
    // Con el programa terminado, una ráfaga no hace nada.
    c.asm("li a7, 10\necall").await;
    let v = c.ok("/api/run-burst", json!({})).await;
    assert_eq!(v["halt"]["reason"], "exit");
    assert_eq!(c.ok("/api/run-burst", json!({})).await["cycles"], 0);
}

#[tokio::test]
async fn inputs_reach_the_program() {
    let c = Client::new();
    // s2 = INPUT_STATE, s3 acumula teclas en base 256, s4 = interruptores, eco de la UART.
    c.asm(
        "li s0, 0x40010000\nli s1, 0x40020000\nli s5, 0x40030000\n\
        b: lw s2, 0(s0)\nlw t0, 4(s0)\nbeqz t0, n\nslli s3, s3, 8\nadd s3, s3, t0\n\
        n: lw s4, 4(s5)\nsw s4, 0(s5)\nlw t0, 8(s1)\nandi t0, t0, 2\nbeqz t0, b\nlw t0, 4(s1)\nsw t0, 0(s1)\nj b",
    )
    .await;
    let v = c.ok("/api/soc/input", json!({ "state": 0b1001 })).await;
    assert_eq!(
        (&v["state"], &v["soc"]["keys_pending"]),
        (&json!(9), &json!(2))
    );
    // Mantenerlo pulsado no repite; una tecla explícita sí se encola.
    c.ok("/api/soc/input", json!({ "state": 0b1000 })).await;
    c.ok("/api/soc/input", json!({ "state": 0b1000, "key": "x" }))
        .await;
    c.ok("/api/soc/switches", json!({ "state": 0xA5 })).await;
    let v = c
        .ok("/api/soc/uart/send", json!({ "data": "hola ñ" }))
        .await;
    assert_eq!((&v["accepted"], &v["dropped"]), (&json!(7), &json!(0)));
    c.ok("/api/soc/uart/send", json!({ "bytes": [33, 10] }))
        .await;

    let v = c.ok("/api/run-burst", json!({ "max_cycles": 2000 })).await;
    assert_eq!(v["soc"]["uart_tx_log"], "hola ñ!\n");
    assert_eq!(v["soc"]["leds"], 0xA5);
    let (_, s) = c.get("/api/state").await;
    let r = &s["registers"];
    assert_eq!((&r[18], &r[20]), (&json!(8), &json!(0xA5)));
    assert_eq!(r[19], u32::from_be_bytes([0, b'w', b'd', b'x']));

    // La FIFO se llena: el resto se descarta y se dice.
    let v = c
        .ok("/api/soc/uart/send", json!({ "data": "a".repeat(4000) }))
        .await;
    assert_eq!(
        (&v["accepted"], &v["dropped"]),
        (&json!(1024), &json!(2976))
    );
}

#[tokio::test]
async fn state_exposes_the_soc_without_breaking_v1() {
    let c = Client::new();
    c.asm("la t0, h\ncsrw mtvec, t0\necall\nb: j b\nh: csrr t1, mepc\naddi t1, t1, 4\ncsrw mepc, t1\nmret")
        .await;
    c.ok(
        "/api/config",
        json!({ "l2": { "enabled": true, "ways": 8 } }),
    )
    .await;
    c.ok("/api/run", json!({ "max_cycles": 500 })).await;
    let (_, s) = c.get("/api/state").await;
    for key in [
        "leds",
        "switches",
        "seven_seg",
        "uart_tx_log",
        "clint",
        "m_csrs",
        "traps_taken",
        "l2_cache",
    ] {
        assert!(!s["soc"][key].is_null(), "soc.{key}");
    }
    assert_eq!(s["soc"]["traps_taken"], 1);
    assert_eq!(s["soc"]["m_csrs"]["mcause"], 11);
    assert_eq!(s["soc"]["clint"]["mtime"], "0x00000000000001f4");
    assert_eq!(s["config"]["l2"]["ways"], 8);
    assert_eq!(
        s["l2"]["stats"]["accesses"],
        s["soc"]["l2_cache"]["accesses"]
    );
    // Los campos de la v1 siguen en su sitio.
    for key in [
        "program_id",
        "program_name",
        "config",
        "tick",
        "cycle",
        "can_step_back",
        "pc",
        "registers",
        "register_write",
        "halt",
        "ebreak",
        "metrics",
        "pipeline",
        "last_instruction",
        "l1i",
        "l1d",
        "console",
        "recent_writes",
        "breakpoints",
        "memory",
    ] {
        assert!(s.get(key).is_some(), "{key}");
    }
    // La memoria muestra los periféricos como mapeados, sin consumir nada.
    c.ok("/api/soc/uart/send", json!({ "data": "k" })).await;
    let (_, m) = c.get("/api/memory?addr=0x40020000&len=16").await;
    assert_eq!(m["mapped"], "1111111111110000");
    assert_eq!(
        m["hex"],
        "000000006b000000030000000000 0000".replace(' ', "")
    );
    assert_eq!(c.get("/api/state").await.1["soc"]["uart_rx_pending"], 1);
}

#[tokio::test]
async fn invalid_soc_requests() {
    let c = Client::new();
    for (path, body) in [
        ("/api/soc/input", json!({ "state": 64 })),
        ("/api/soc/input", json!({ "state": -1 })),
        ("/api/soc/input", json!({ "key": "ab" })),
        ("/api/soc/input", json!({ "key": "ñ" })),
        ("/api/soc/input", json!({ "otro": 1 })),
        ("/api/soc/switches", json!({ "state": 256 })),
        ("/api/soc/switches", json!({})),
        ("/api/soc/uart/send", json!({ "data": [1, 256] })),
        ("/api/soc/uart/send", json!({})),
        ("/api/run-burst", json!({ "max_cycles": "x" })),
        ("/api/run-burst", json!({ "turbo": true })),
    ] {
        let (s, v) = c.post(path, body.clone()).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{path} {body}");
        assert!(v["error"].as_str().unwrap().len() > 5);
    }
    let (s, _) = c
        .post("/api/soc/uart/send", json!({ "data": "a".repeat(5000) }))
        .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    let (s, _) = c.get("/api/run-burst").await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn an_endless_wfi_does_not_hang_the_server() {
    let c = Client::new();
    c.asm("li t0, 0x800\ncsrw mie, t0\nwfi\nli s0, 1\nb: j b")
        .await;
    let v = c.ok("/api/run-burst", json!({ "fast_mode": true })).await;
    assert_eq!(
        (&v["cycles"], &v["instructions"]),
        (&json!(100_000), &json!(3))
    );
    c.ok("/api/soc/input", json!({ "key": 65 })).await;
    let v = c.ok("/api/run-burst", json!({ "max_cycles": 100 })).await;
    assert!(v["instructions"].as_u64().unwrap() > 10);
}

#[tokio::test]
async fn physical_controls_survive_loading_a_program() {
    let c = Client::new();
    c.ok("/api/soc/switches", json!({"state": 165})).await;
    c.ok("/api/soc/input", json!({"state": 1})).await;
    let v = c.asm("li t0, 0x40030000\nlw t1, 4(t0)").await;
    assert_eq!(v["state"]["soc"]["switches"], 165);
    assert_eq!(v["state"]["soc"]["buttons"], 1);
    let v = c.ok("/api/run", json!({})).await;
    assert_eq!(v["state"]["registers"][6], 165);
}

#[tokio::test]
async fn input_errors_explain_the_expected_value() {
    let c = Client::new();
    c.asm("nop").await;
    for (path, body, expected) in [
        ("/api/soc/input", json!({"key": 300}), "carácter ASCII"),
        ("/api/soc/input", json!({"key": "ab"}), "carácter ASCII"),
        ("/api/soc/input", json!({"key": "ñ"}), "carácter ASCII"),
        ("/api/soc/input", json!({"key": 0}), "carácter ASCII"),
        (
            "/api/soc/uart/send",
            json!({"data": [1, 256]}),
            "lista de bytes",
        ),
        (
            "/api/soc/uart/send",
            json!({"data": null}),
            "lista de bytes",
        ),
    ] {
        let (status, v) = c.post(path, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(v["error"].as_str().unwrap().contains(expected), "{v}");
    }
}
