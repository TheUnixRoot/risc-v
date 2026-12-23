//! Integración HTTP sobre el router real, sin abrir puertos.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use rv32_server::session::{Sessions, MAX_SESSIONS};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const ELF: &[u8] = include_bytes!("../../rv32-core/tests/fixtures/primes.elf");
const TEXT: u64 = 0x0040_0000;
const DATA: u64 = 0x1000_0000;

struct Client {
    app: Router,
    session: &'static str,
}

impl Client {
    fn new() -> Self {
        Client {
            app: rv32_server::app(),
            session: "sesion-de-prueba",
        }
    }
    async fn send(&self, req: Request<Body>) -> (StatusCode, Vec<u8>) {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (status, body.to_vec())
    }
    async fn json(&self, req: Request<Body>) -> (StatusCode, Value) {
        let (s, b) = self.send(req).await;
        (s, serde_json::from_slice(&b).expect("respuesta JSON"))
    }
    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let req = Request::get(path).header("x-session-id", self.session);
        self.json(req.body(Body::empty()).unwrap()).await
    }
    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::post(path)
            .header("x-session-id", self.session)
            .header("content-type", "application/json");
        self.json(req.body(Body::from(body.to_string())).unwrap())
            .await
    }
    async fn ok(&self, path: &str, body: Value) -> Value {
        let (s, v) = self.post(path, body).await;
        assert_eq!(s, StatusCode::OK, "{path}: {v}");
        assert_eq!(v["ok"], true);
        v
    }
    async fn asm(&self, src: &str) -> Value {
        self.ok("/api/load/asm", json!({ "source": src })).await
    }
}

#[tokio::test]
async fn health_and_static_files() {
    let c = Client::new();
    let (s, v) = c.get("/api/health").await;
    assert_eq!((s, &v["status"]), (StatusCode::OK, &json!("ok")));

    for path in ["/", "/index.html"] {
        let req = Request::get(path).body(Body::empty()).unwrap();
        let res = c.app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
        assert!(res.headers().contains_key("content-security-policy"));
        let html = res.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&html).contains("rv32-studio"));
    }
    for path in ["/nada.js", "/../Cargo.toml", "/%2e%2e/Cargo.toml"] {
        let req = Request::get(path).body(Body::empty()).unwrap();
        assert_eq!(c.send(req).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    let (s, v) = c.get("/api/nada").await;
    assert_eq!((s, &v["ok"]), (StatusCode::NOT_FOUND, &json!(false)));
    let (s, _) = c.get("/api/step").await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn every_example_loads_and_runs() {
    let c = Client::new();
    let (_, v) = c.get("/api/examples").await;
    let list = v["examples"].as_array().unwrap();
    assert_eq!(list.len(), 10);
    for e in list {
        let body = json!({"source": e["source"], "name": e["id"], "config": e["recommended"]});
        let v = c.ok("/api/load/asm", body).await;
        assert_eq!(v["program"]["name"], e["id"]);
        assert_eq!(v["state"]["config"], e["recommended"]);
        let v = c.ok("/api/run", json!({})).await;
        if e["soc"] == true {
            // Los del SoC no terminan: se detienen en el límite de ciclos, sin errores.
            assert_eq!(v["stop"]["reason"], "max_cycles", "{}", e["id"]);
            assert!(v["state"]["halt"].is_null());
            continue;
        }
        assert_eq!(v["stop"]["reason"], "halted", "{}", e["id"]);
        assert_eq!(v["state"]["halt"]["reason"], "exit");
        assert_eq!(v["state"]["halt"]["code"], 0);
        assert!(!v["state"]["console"]["text"].as_str().unwrap().is_empty());
    }
}

#[tokio::test]
async fn invalid_assembly_reports_every_error_and_keeps_the_program() {
    let c = Client::new();
    let before = c.asm("li a0, 1").await["program"]["program_id"].clone();
    let (s, v) = c
        .post(
            "/api/load/asm",
            json!({"source": "nop\n  foo a0\naddi a0, a0, 9999"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["ok"], false);
    let d = v["diagnostics"].as_array().unwrap();
    assert_eq!((&d[0]["line"], &d[0]["column"]), (&json!(2), &json!(3)));
    assert!(d[0]["message"].as_str().unwrap().contains("foo"));
    assert_eq!(c.get("/api/state").await.1["program_id"], before);
}

/// Tras reiniciar el servidor los identificadores no se repiten, y JavaScript los guarda exactos.
#[tokio::test]
async fn program_ids_start_from_the_clock() {
    let millis = || {
        let now = std::time::SystemTime::now();
        now.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let c = Client::new();
    let first = c.asm("nop").await["program"]["program_id"]
        .as_u64()
        .unwrap();
    let second = c.asm("nop").await["program"]["program_id"]
        .as_u64()
        .unwrap();
    assert!(second > first);
    // Solo cuenta el arranque: el contador avanza mucho menos de 1000 por milisegundo.
    assert!(first / 1000 <= millis() && first / 1000 > millis() - 600_000);
    assert!(second < 1 << 53);
}

#[tokio::test]
async fn step_and_step_back() {
    let c = Client::new();
    c.asm("li a0, 7\nli a1, 8\nadd a2, a0, a1").await;
    let v = c.ok("/api/step", json!({})).await;
    assert_eq!((&v["steps"], &v["state"]["cycle"]), (&json!(1), &json!(1)));
    let at5 = c.ok("/api/step", json!({"cycles": 4})).await;
    assert_eq!(at5["state"]["registers"][10], 7);
    assert_eq!(at5["state"]["register_write"]["reg"], 10);
    assert_eq!(at5["state"]["pipeline"]["stages"][4]["state"], "WB");
    // add a2 está en EX y recibe los dos operandos por adelantamiento.
    assert_eq!(
        at5["state"]["pipeline"]["forwards"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        at5["state"]["pipeline"]["latches"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let v = c.ok("/api/step", json!({"cycles": 1000})).await;
    assert_eq!(v["state"]["registers"][12], 15);
    assert_eq!(v["state"]["halt"]["reason"], "end_of_text");
    let undo = v["state"]["tick"].as_u64().unwrap() - 5;
    let v = c.ok("/api/step-back", json!({"cycles": undo})).await;
    assert_eq!(v["steps"], undo);
    assert_eq!(v["state"], at5["state"]);
    let v = c.ok("/api/step-back", json!({"cycles": 100})).await;
    assert_eq!((&v["steps"], &v["state"]["cycle"]), (&json!(5), &json!(0)));
}

#[tokio::test]
async fn infinite_loop_is_bounded() {
    let c = Client::new();
    c.asm("j .").await;
    for body in [json!({}), json!({"max_cycles": 4_000_000_000u64})] {
        let v = c.ok("/api/run", body).await;
        assert_eq!(
            (&v["steps"], &v["stop"]["reason"]),
            (&json!(100_000), &json!("max_cycles"))
        );
    }
    let v = c.ok("/api/step", json!({"cycles": u64::MAX})).await;
    assert_eq!(v["steps"], 100_000);
    let v = c.ok("/api/run", json!({"max_cycles": 10})).await;
    assert_eq!(v["steps"], 10);
}

#[tokio::test]
async fn breakpoints_stop_run() {
    let c = Client::new();
    c.asm("li t0, 2\nb: addi t0, t0, -1\nbnez t0, b\nnop").await;
    let v = c
        .ok(
            "/api/breakpoints",
            json!({"pcs": ["0x00400004", TEXT + 12]}),
        )
        .await;
    assert_eq!(v["breakpoints"], json!([TEXT + 4, TEXT + 12]));
    for pc in [TEXT + 4, TEXT + 4, TEXT + 12] {
        let v = c.ok("/api/run", json!({})).await;
        assert_eq!(v["stop"], json!({"reason": "breakpoint", "pc": pc}));
    }
    assert_eq!(
        c.ok("/api/run", json!({})).await["stop"]["reason"],
        "halted"
    );
    // Se conservan al reiniciar y se pueden quitar.
    let v = c.ok("/api/reset", json!({})).await;
    assert_eq!(v["state"]["cycle"], 0);
    assert_eq!(v["state"]["breakpoints"].as_array().unwrap().len(), 2);
    c.ok("/api/breakpoints", json!({"pcs": []})).await;
    assert_eq!(
        c.ok("/api/run", json!({})).await["stop"]["reason"],
        "halted"
    );

    for bad in [
        json!([TEXT + 2]),
        json!(["0x0"]),
        json!(["zz"]),
        json!([-1]),
        json!("x"),
    ] {
        let (s, v) = c.post("/api/breakpoints", json!({ "pcs": bad })).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    }
}

#[tokio::test]
async fn hardware_configuration() {
    let c = Client::new();
    c.asm("lw a0, 0(sp)\nadd a1, a0, a0").await;
    c.ok("/api/step", json!({"cycles": 3})).await;
    let v = c
        .ok(
            "/api/config",
            json!({"forwarding": false, "branch_predictor": "btb_two_bit",
                   "l1d": {"enabled": true, "num_sets": 4, "write_policy": "write_through"}}),
        )
        .await;
    let s = &v["state"];
    assert_eq!(s["cycle"], 0, "cambiar el hardware reinicia");
    assert_eq!(s["config"]["forwarding"], false);
    assert_eq!(s["config"]["l1d"]["num_sets"], 4);
    assert_eq!(s["config"]["l1d"]["ways"], 2, "lo no indicado se conserva");
    assert_eq!(s["l1d"]["lines"].as_array().unwrap().len(), 8);
    assert!(s["l1i"].is_null());

    let v = c.ok("/api/run", json!({})).await;
    let m = &v["state"]["metrics"];
    assert_eq!(
        (&m["data_stalls"], &m["dcache_stalls"]),
        (&json!(2), &json!(10))
    );
    let last = &v["state"]["l1d"]["last_access"];
    assert_eq!(
        (&last["hit"], &last["address"]),
        (&json!(false), &json!(0x7FFF_FFF0u32))
    );

    let v = c.ok("/api/config", json!({"mode": "single"})).await;
    assert!(v["state"]["pipeline"].is_null());

    for (bad, reason) in [
        (json!({"l1d": {"num_sets": 3}}), "potencia de 2"),
        (json!({"l1d": {"num_sets": -4}}), "no válida"),
        (json!({"turbo": true}), "turbo"),
        (json!({"mode": "vliw"}), "vliw"),
        (json!([1]), "objeto"),
    ] {
        let (s, v) = c.post("/api/config", bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v["error"].as_str().unwrap().contains(reason), "{v}");
    }
}

#[tokio::test]
async fn elf_upload_raw_and_multipart() {
    let c = Client::new();
    let req = Request::post("/api/load/elf")
        .header("x-session-id", c.session)
        .header("x-file-name", "primes.elf")
        .body(Body::from(ELF))
        .unwrap();
    let (s, v) = c.json(req).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (&v["program"]["kind"], &v["program"]["name"]),
        (&json!("elf"), &json!("primes.elf"))
    );
    assert!(v["program"]["listing"].as_array().unwrap().len() > 50);
    let v = c.ok("/api/run", json!({})).await;
    assert_eq!(v["state"]["halt"]["code"], 75);

    let mut form = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"m.elf\"\r\nContent-Type: application/octet-stream\r\n\r\n".to_vec();
    form.extend_from_slice(ELF);
    form.extend_from_slice(b"\r\n--XX--\r\n");
    let req = Request::post("/api/load/elf")
        .header("content-type", "multipart/form-data; boundary=XX")
        .body(Body::from(form))
        .unwrap();
    let (s, v) = c.json(req).await;
    assert_eq!(
        (s, &v["program"]["name"]),
        (StatusCode::OK, &json!("m.elf"))
    );

    let req = Request::post("/api/load/elf")
        .body(Body::from("no soy un elf"))
        .unwrap();
    let (s, v) = c.json(req).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("ELF"));
}

#[tokio::test]
async fn memory_reads_are_coherent_and_paged() {
    let c = Client::new();
    c.ok("/api/config", json!({"l1d": {"enabled": true}})).await;
    c.asm(".data\nv: .word 0x11223344\n.text\nla a0, v\nli a1, 0x55\nsb a1, 0(a0)")
        .await;
    c.ok("/api/run", json!({})).await;
    // El store sigue en L1D (write-back), pero la vista es la que ve el programa.
    let (_, v) = c.get("/api/memory?addr=0x10000000&len=8").await;
    assert_eq!(v["hex"], "5533221100000000");
    assert_eq!(v["mapped"], "11111111");
    assert_eq!(v["recent_writes"][0]["addr"], DATA);
    let (_, v) = c.get("/api/state?mem=0x10000000&len=4").await;
    assert_eq!(v["memory"]["requested"]["hex"], "55332211");
    let (_, v) = c.get("/api/memory?addr=4294967292&len=8").await;
    assert_eq!(v["mapped"], "00000000");
    for bad in [
        "",
        "?addr=xyz",
        "?addr=0&len=0",
        "?addr=0&len=99999",
        "?addr=0x1FFFFFFFF",
    ] {
        let (s, _) = c.get(&format!("/api/memory{bad}")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn malformed_requests() {
    let c = Client::new();
    let post = |ct: Option<&str>, body: &str| {
        let mut r = Request::post("/api/load/asm");
        if let Some(ct) = ct {
            r = r.header("content-type", ct);
        }
        r.body(Body::from(body.to_owned())).unwrap()
    };
    let json_ct = Some("application/json");
    for (req, status) in [
        (post(json_ct, "{"), StatusCode::BAD_REQUEST),
        (post(json_ct, "{}"), StatusCode::BAD_REQUEST),
        (post(json_ct, "{\"source\": 5}"), StatusCode::BAD_REQUEST),
        (
            post(Some("text/plain"), "{\"source\": \"nop\"}"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            post(None, "{\"source\": \"nop\"}"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            post(
                json_ct,
                &format!("{{\"source\": \"{}\"}}", "#".repeat(2 << 20)),
            ),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            post(json_ct, &" ".repeat(9 << 20)),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let (s, v) = c.json(req).await;
        assert_eq!(s, status, "{v}");
    }
    let req = Request::get("/api/state")
        .header("x-session-id", "../etc")
        .body(Body::empty())
        .unwrap();
    assert_eq!(c.json(req).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sessions_are_isolated_and_bounded() {
    let store = Arc::new(Sessions::default());
    let app = rv32_server::app_with(store.clone());
    let client = |session| Client {
        app: app.clone(),
        session,
    };
    let (a, b) = (client("sesion-aaaa"), client("sesion-bbbb"));
    a.asm("li a0, 1").await;
    b.asm("li a0, 2").await;
    a.ok("/api/run", json!({})).await;
    b.ok("/api/run", json!({})).await;
    assert_eq!(a.get("/api/state").await.1["registers"][10], 1);
    assert_eq!(b.get("/api/state").await.1["registers"][10], 2);

    for i in 0..MAX_SESSIONS + 20 {
        store.get(&format!("relleno-{i:04}")).unwrap();
        // `a` sigue activa: no debe ser la descartada.
        store.get("sesion-aaaa").unwrap();
    }
    assert_eq!(store.len(), MAX_SESSIONS);
    assert_eq!(a.get("/api/state").await.1["registers"][10], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saturated_session_does_not_block_the_others() {
    // Cada ecall recorre 64 KiB: 100 000 ciclos así tardarían casi un minuto.
    let heavy = Client::new();
    heavy
        .asm(".data\ns: .byte 65 : 70000\n.text\nla a0, s\nli a7, 4\nb: ecall\nj b")
        .await;
    let start = std::time::Instant::now();
    let requests: Vec<_> = (0..700)
        .map(|_| {
            let app = heavy.app.clone();
            tokio::spawn(async move {
                let req = Request::post("/api/run").header("x-session-id", "sesion-de-prueba");
                app.oneshot(req.body(Body::empty()).unwrap()).await
            })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let other = Client {
        app: heavy.app.clone(),
        session: "otra-sesion",
    };
    let v = other.ok("/api/step", json!({})).await;
    assert_eq!(v["steps"], 1);
    let v = heavy
        .app
        .clone()
        .oneshot(Request::get("/api/health").body(Body::empty()).unwrap());
    assert_eq!(v.await.unwrap().status(), StatusCode::OK);
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    for r in &requests {
        r.abort();
    }
}

#[tokio::test]
async fn run_and_step_have_a_time_limit() {
    let c = Client::new();
    c.asm(".data\ns: .byte 65 : 70000\n.text\nla a0, s\nli a7, 4\nb: ecall\nj b")
        .await;
    for path in ["/api/run", "/api/step"] {
        let start = std::time::Instant::now();
        let body = if path == "/api/run" {
            json!({})
        } else {
            json!({ "cycles": 100_000 })
        };
        let v = c.ok(path, body).await;
        let steps = v["steps"].as_u64().unwrap();
        assert!(steps > 0 && steps <= 100_000);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}

#[tokio::test]
async fn other_web_sites_cannot_drive_the_simulator() {
    let c = Client::new();
    let post = |path: &str, headers: &[(&str, &str)], body: &'static str| {
        let mut req = Request::post(path).header("host", "localhost:8080");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.body(Body::from(body)).unwrap()
    };
    let status = |req| async { c.send(req).await.0 };
    let nop = r#"{"source":"nop"}"#;
    let json = ("content-type", "application/json");
    // Un cuerpo sin tipo no es JSON; una petición vacía no lo necesita.
    assert_eq!(status(post("/api/load/asm", &[], nop)).await, 415);
    assert_eq!(status(post("/api/step", &[], "")).await, 200);
    for (header, value, want) in [
        ("sec-fetch-site", "cross-site", 403),
        ("sec-fetch-site", "same-site", 403),
        ("sec-fetch-site", "same-origin", 200),
        ("origin", "https://evil.example", 403),
        ("origin", "null", 403),
        ("origin", "http://localhost:8080", 200),
    ] {
        let extra = (header, value);
        assert_eq!(
            status(post("/api/load/asm", &[json, extra], nop)).await,
            want,
            "{extra:?}"
        );
        assert_eq!(
            status(post("/api/reset", &[extra], "")).await,
            want,
            "{extra:?}"
        );
    }
}
