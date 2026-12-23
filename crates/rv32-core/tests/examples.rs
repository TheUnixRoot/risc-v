//! Los ejemplos embebidos ensamblan y producen la salida esperada.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::{asm, run_single};
use rv32_core::config::{CacheConfig, L2Config, Mode, SimConfig};
use rv32_core::examples::{all, find};
use rv32_core::machine::Halt;
use rv32_core::simulator::{Burst, Simulator, StopReason};

fn check(id: &str, output: &str) {
    let m = run_single(&asm(find(id).expect("existe").source));
    assert_eq!(m.arch.halt, Some(Halt::Exit { code: 0 }), "{id}");
    assert_eq!(m.arch.console.text(), output, "{id}");
}

#[test]
fn catalogue_is_complete() {
    let ids: Vec<_> = all().iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), 10);
    assert_eq!(all().iter().filter(|e| e.soc).count(), 4);
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
    assert!(all().iter().all(|e| e.recommended.validate().is_ok()));
    assert!(find("01_fibonacci.s").is_some() && find("nada").is_none());
}
#[test]
fn fibonacci() {
    check("01_fibonacci", "Fibonacci: 0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233, 377, 610, 987, 1597, 2584, 4181\n");
}
#[test]
fn hazards() {
    // Réplica en Rust del bucle.
    let v = [3u32, 1, 4, 1, 5, 9, 2, 6];
    let acc = (1..=50u32).rev().fold(0u32, |acc, i| {
        let t0 = i + 7;
        let t1 = t0 + t0;
        let t2 = t1 + t0;
        acc + v[(i & 7) as usize] + ((t2 ^ t1) + 1) + (i + 3)
    });
    check("02_hazards_forwarding", &format!("Resultado: {acc}\n"));
}
#[test]
fn branches() {
    check(
        "03_branch_prediction",
        "Predecible: 192\nAlternante: 3264\n",
    );
}
#[test]
fn cache_traversal() {
    check(
        "04_cache_row_vs_col",
        "Suma por filas: 1536\nSuma por columnas: 1536\n",
    );
}
#[test]
fn quicksort() {
    check("05_quicksort_recursive", "Antes:   42 -7 19 3 88 -55 0 23 7 64 -1 15 31 2 99 -20 \nDespués: -55 -20 -7 -1 0 2 3 7 15 19 23 31 42 64 88 99 \n");
}
#[test]
fn ternary_gemv() {
    let m = run_single(&asm(find("06_ternary_gemv").expect("existe").source));
    let out = m.arch.console.text();
    assert!(
        out.starts_with("y = 49 -41 122 71 -54 -40 78 7 \n"),
        "{out}"
    );
    assert!(out.ends_with("Resultados idénticos\n"), "{out}");
    let cost = |tag: &str| -> u32 {
        let rest = out.split(tag).nth(1).expect(tag);
        rest.split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .expect("coste")
    };
    assert!(
        cost("Ternaria RV32I: ") < cost("Multiplicación RV32M: "),
        "{out}"
    );
}

// --- SoC -------------------------------------------------------------------

/// Monociclo, pipeline y pipeline con toda la jerarquía de cachés.
fn machines(src: &str) -> [Simulator; 3] {
    let mut caches = SimConfig {
        l1i: CacheConfig {
            enabled: true,
            ..Default::default()
        },
        l2: L2Config {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    caches.l1d = caches.l1i.clone();
    let single = SimConfig {
        mode: Mode::Single,
        ..Default::default()
    };
    [single, SimConfig::default(), caches].map(|c| Simulator::new(asm(src), c).unwrap())
}

fn source(id: &str) -> &'static str {
    find(id).unwrap().source
}

/// Avanza hasta el siguiente fotograma confirmado y devuelve la pantalla.
fn frame(s: &mut Simulator) -> Vec<u32> {
    let burst = Burst {
        max_cycles: 3_000_000,
        fast: true,
        stop_on_frame_commit: true,
    };
    assert_eq!(s.run_burst(&burst, || true), StopReason::FrameCommit);
    s.arch().sys.soc.screen().to_vec()
}

fn run(s: &mut Simulator, max_cycles: u64) {
    let burst = Burst {
        max_cycles,
        fast: true,
        stop_on_frame_commit: false,
    };
    assert_eq!(s.run_burst(&burst, || true), StopReason::MaxCycles);
}

#[test]
fn game_of_life_follows_the_rules_on_every_machine() {
    let mut sims = machines(source("07_game_of_life_64x64"));
    let mut previous: Option<Vec<u32>> = None;
    for generation in 1..=4 {
        let [a, b, c] = &mut sims;
        let screen = frame(a);
        assert!(screen == frame(b), "generación {generation}: pipeline");
        assert!(screen == frame(c), "generación {generation}: con cachés");
        assert_eq!(a.arch().sys.soc.seven_seg(), generation);
        assert!(screen.iter().filter(|p| **p != 0).count() > 150);
        if let Some(old) = &previous {
            assert!(screen != *old);
            assert_follows_the_rules(old, &screen);
        }
        previous = Some(screen);
    }
    // ESPACIO siembra más ruido.
    let [mut s, ..] = sims;
    let before = frame(&mut s).iter().filter(|p| **p == BORN).count();
    s.with_soc(|soc| soc.push_key(b' '));
    frame(&mut s);
    let after = frame(&mut s).iter().filter(|p| **p == BORN).count();
    assert!(after > before + 50, "{before} -> {after}");
}

const BORN: u32 = 0x80FF60;
const LIVES: u32 = 0x2080FF;

/// Regla B3/S23 sobre un toro, calculada aparte, con sus colores.
fn assert_follows_the_rules(old: &[u32], new: &[u32]) {
    const DIED: u32 = 0x601010;
    let alive: Vec<bool> = old.iter().map(|p| matches!(*p, BORN | LIVES)).collect();
    for (at, pixel) in new.iter().enumerate() {
        let (x, y) = (at % 64, at / 64);
        let around = (0..9).filter(|i| *i != 4);
        let near = around.filter(|i| alive[(y + 63 + i / 3) % 64 * 64 + (x + 63 + i % 3) % 64]);
        let expected = match (alive[at], near.count()) {
            (false, 3) => BORN,
            (true, 2 | 3) => LIVES,
            (true, _) => DIED,
            _ => 0,
        };
        assert_eq!(*pixel, expected, "({x}, {y})");
    }
}

/// Celdas vivas de un rectángulo, relativas a su esquina.
fn living(screen: &[u32], (x0, y0): (usize, usize), (w, h): (usize, usize)) -> Vec<(usize, usize)> {
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|(x, y)| matches!(screen[(y0 + y) * 64 + x0 + x], BORN | LIVES))
        .collect()
}

/// El mundo inicial muestra lo que promete el ejemplo, y durante un buen rato.
#[test]
fn game_of_life_patterns_survive() {
    let [mut s, ..] = machines(source("07_game_of_life_64x64"));
    let mut screens = vec![Vec::new()];
    for _ in 0..301 {
        screens.push(frame(&mut s));
    }
    for g in 1..301 {
        assert_follows_the_rules(&screens[g], &screens[g + 1]);
    }
    // Hay vida que cruza entre el borde inferior y el superior.
    let row = |g: usize, y: usize| living(&screens[g], (0, y), (64, 1)).len();
    assert!((1..=301).any(|g| row(g, 0) > 0 && row(g, 63) > 0));

    let gun = |g: usize| living(&screens[g], (0, 0), (38, 11));
    let pulsar = |g: usize| living(&screens[g], (44, 1), (17, 17));
    for corner in [(4, 24), (14, 20), (52, 24)] {
        // Un planeador se repite cada 4 generaciones, una casilla más abajo y a la derecha.
        let at = |g: usize, d: usize| living(&screens[g], (corner.0 + d, corner.1 + d), (4, 4));
        assert_eq!(at(1, 0).len(), 5, "planeador de {corner:?}");
        assert_eq!(at(1, 0), at(5, 1), "planeador de {corner:?}");
    }
    assert_eq!(gun(1).len(), 39);
    assert_eq!(pulsar(1).len(), 56);
    assert_ne!(gun(1), gun(2));
    for g in 1..=271 {
        assert_eq!(gun(g), gun(g + 30), "cañón, generación {g}");
    }
    for g in 1..=100 {
        assert_eq!(pulsar(g), pulsar(g + 3), "púlsar, generación {g}");
    }
}

const HEAD: u32 = 0xC0FF40;
const FRUIT: u32 = 0xFF3030;
const BODY: u32 = 0x20A040;

/// Snake con pasos cortos para que la prueba sea rápida.
fn snake() -> String {
    let src = source("08_snake_64x64");
    let fast = src
        .replace(".eqv PAUSA,      1200000", ".eqv PAUSA, 2500")
        .replace(".eqv PAUSA_MIN,  500000", ".eqv PAUSA_MIN, 2000")
        .replace(".eqv ACELERA,    35000", ".eqv ACELERA, 100");
    assert_eq!(
        fast.matches(", 2500\n").count() + fast.matches(", 2500 ").count(),
        1
    );
    fast
}

/// Casilla (x, y) del único bloque de ese color.
fn cell(screen: &[u32], color: u32) -> Option<(i32, i32)> {
    let at = screen.iter().position(|p| *p == color)?;
    let (x, y) = (at % 64 / 4, at / 256);
    for (dy, dx) in (0..16).map(|i| (i / 4, i % 4)) {
        assert_eq!(
            screen[(y * 4 + dy) * 64 + x * 4 + dx],
            color,
            "bloque de 4×4"
        );
    }
    Some((x as i32, y as i32))
}

#[test]
fn snake_moves_with_the_buttons() {
    for mut s in machines(&snake()) {
        let screen = frame(&mut s);
        assert_eq!(cell(&screen, HEAD), Some((5, 8)));
        assert_eq!(screen.iter().filter(|p| **p == BODY).count(), 3 * 16);
        assert!(cell(&screen, FRUIT).is_some());
        assert_eq!(cell(&frame(&mut s), HEAD), Some((6, 8)));
        // Izquierda es un giro de 180°: se ignora.
        s.with_soc(|soc| soc.set_buttons(4));
        assert_eq!(cell(&frame(&mut s), HEAD), Some((7, 8)));
        // Abajo, y mantenerlo pulsado no impide girar después con otro botón.
        s.with_soc(|soc| soc.set_buttons(2));
        assert_eq!(cell(&frame(&mut s), HEAD), Some((7, 9)));
        s.with_soc(|soc| soc.set_buttons(2 | 4));
        assert_eq!(cell(&frame(&mut s), HEAD), Some((6, 9)));
        assert_eq!(cell(&frame(&mut s), HEAD), Some((5, 9)));
        // Dos teclas rápidas en la cola: un giro por paso.
        s.with_soc(|soc| {
            soc.push_key(b's');
            soc.push_key(b'd');
        });
        assert_eq!(cell(&frame(&mut s), HEAD), Some((5, 10)));
        assert_eq!(cell(&frame(&mut s), HEAD), Some((6, 10)));
    }
}

/// Una partida completa jugada por un piloto automático, con fin y reinicio.
#[test]
fn snake_eats_grows_dies_and_restarts() {
    let [_, mut s, _] = machines(&snake());
    let mut screen = frame(&mut s);
    let mut dir = (1, 0);
    let mut eaten = 0;
    for _ in 0..400 {
        if eaten == 5 {
            break;
        }
        let (h, f) = (cell(&screen, HEAD).unwrap(), cell(&screen, FRUIT).unwrap());
        let free = |(dx, dy): (i32, i32)| {
            let (x, y) = (h.0 + dx, h.1 + dy);
            (0..16).contains(&x)
                && (0..16).contains(&y)
                && screen[(y * 256 + x * 4) as usize] != BODY
        };
        let best = [(0, -1), (0, 1), (-1, 0), (1, 0)]
            .into_iter()
            .enumerate()
            .filter(|(_, d)| free(*d) && (d.0 + dir.0, d.1 + dir.1) != (0, 0))
            .min_by_key(|(_, d)| (h.0 + d.0 - f.0).abs() + (h.1 + d.1 - f.1).abs())
            .expect("hay salida");
        dir = best.1;
        s.with_soc(|soc| {
            soc.set_buttons(0);
            soc.push_key(b"wsad"[best.0]);
        });
        screen = frame(&mut s);
        if cell(&screen, HEAD) == Some(f) {
            eaten += 1;
            let soc = &s.arch().sys.soc;
            assert_eq!((soc.seven_seg(), soc.leds()), (eaten, (1 << eaten) - 1));
            let body = screen.iter().filter(|p| **p == BODY).count();
            assert_eq!(body, (3 + eaten as usize) * 16);
        }
    }
    assert_eq!(eaten, 5);

    // Contra la pared: sin tocar nada acaba chocando y la pantalla se tiñe de rojo.
    s.with_soc(|soc| soc.set_buttons(0));
    let red = |screen: &[u32]| {
        let at = |p: &u32| p >> 16 > 0x40 && p & 0xFFFF <= 0x2020;
        screen.iter().filter(|p| at(p)).count()
    };
    let mut frames = 0;
    while red(&frame(&mut s)) < 4096 {
        frames += 1;
        assert!(frames < 60, "no termina");
    }
    assert_eq!(s.arch().sys.soc.seven_seg(), 5);
    // Sigue parpadeando hasta que se pide otra partida.
    let (a, b) = (frame(&mut s), frame(&mut s));
    assert!(a != b);
    for restart in *b"\n " {
        s.with_soc(|soc| soc.push_key(restart));
        let screen = frame(&mut s);
        assert_eq!(cell(&screen, HEAD), Some((5, 8)));
        assert_eq!(s.arch().sys.soc.seven_seg(), 0);
        while red(&frame(&mut s)) < 4096 {}
        frame(&mut s);
    }
    // También con el botón START.
    s.with_soc(|soc| soc.set_buttons(1 << 5));
    assert_eq!(cell(&frame(&mut s), HEAD), Some((5, 8)));
}

#[test]
fn timer_demo_runs_two_tasks_at_once() {
    // Con un periodo más corto, para que la prueba sea rápida.
    let original = source("09_timer_irq_soc");
    let src = original.replace(".eqv PERIODO,    400000", ".eqv PERIODO, 60000");
    assert!(src != original);
    for mut s in machines(&src) {
        let mut leds = Vec::new();
        let mut screens = Vec::new();
        for n in 1..=5 {
            screens.push(frame(&mut s));
            let soc = &s.arch().sys.soc;
            assert_eq!(soc.seven_seg(), n);
            leds.push(soc.leds());
        }
        assert!(s.metrics().traps_taken >= 3);
        assert_eq!(s.metrics().traps_taken, 5);
        assert_eq!(leds, [2, 4, 8, 16, 32]);
        assert!(screens.windows(2).all(|w| w[0] != w[1]), "barras animadas");
        // Los periodos son exactos: no se acumulan retrasos.
        let now = s.arch().cycle;
        assert!((300_000..310_000).contains(&now), "{now}");
        // Los interruptores cambian el fondo sin parar las interrupciones.
        let top = s.arch().sys.soc.live_pixels()[0];
        s.with_soc(|soc| soc.set_switches(0b0000_0111));
        frame(&mut s);
        let red = s.arch().sys.soc.live_pixels()[..2048].to_vec();
        assert!(red[0] != top && red.iter().all(|p| *p == red[0]));
        assert_eq!(red[0] >> 16, 252);
        // La luz rebota en los extremos.
        for _ in 0..34 {
            frame(&mut s);
            assert_eq!(s.arch().sys.soc.leds().count_ones(), 1);
        }
        assert_eq!(s.arch().sys.soc.seven_seg(), 40);
        assert_eq!(s.arch().sys.soc.leds(), 1 << 10);
    }
}

/// El manejador guarda los registros que usa: interrumpir a mitad del pintado no lo estropea.
#[test]
fn timer_demo_survives_interrupts_while_painting() {
    let src = source("09_timer_irq_soc").replace(".eqv PERIODO,    400000", ".eqv PERIODO, 60000");
    for mut s in machines(&src) {
        frame(&mut s);
        let mut ticks = 1;
        let mut interrupted = 0;
        for (i, delay) in (43_000..52_000).step_by(300).enumerate() {
            run(&mut s, delay);
            let (switches, color) = [(0x07, 0xFC1828), (0xF8, 0x10FCFF)][i % 2];
            s.with_soc(|soc| soc.set_switches(switches));
            // En la primera interrupción el fondo puede estar a medias; en la segunda, ya no.
            let half = frame(&mut s)[..2048]
                .iter()
                .filter(|p| **p == color)
                .count();
            interrupted += usize::from((1..2048).contains(&half));
            let screen = frame(&mut s);
            assert!(screen[..2048].iter().all(|p| *p == color), "{delay}");
            ticks += 2;
            assert_eq!(s.arch().sys.soc.seven_seg(), ticks, "{delay}");
        }
        assert!(interrupted >= 5, "{interrupted}");
    }
}

/// Lo mismo mientras calcula el color: son pocas instrucciones, así que se interrumpe en cada ciclo.
#[test]
fn timer_demo_survives_interrupts_while_mixing_the_color() {
    let src = source("09_timer_irq_soc").replace(".eqv PERIODO,    400000", ".eqv PERIODO, 30000");
    for mut s in machines(&src) {
        frame(&mut s);
        for before in 1..=40 {
            let soc = &s.arch().sys.soc;
            let word = |addr: u32| {
                (0..4)
                    .rev()
                    .fold(0, |v, i| v << 8 | u64::from(soc.peek_byte(addr + i)))
            };
            let left = word(0x0200_4000) - word(0x0200_BFF8);
            run(&mut s, left - before);
            let (switches, color) = [(0x07, 0xFC1828), (0xF8, 0x10FCFF)][before as usize % 2];
            s.with_soc(|soc| soc.set_switches(switches));
            frame(&mut s);
            let screen = frame(&mut s);
            assert!(screen[..2048].iter().all(|p| *p == color), "{before}");
        }
    }
}

/// Y conserva también los registros que el programa principal no usa.
#[test]
fn timer_demo_handler_preserves_every_register() {
    // De x10 a x31, menos los que usa el programa principal: s0-s2 (x8, x9, x18) y t3 (x28).
    let marked: Vec<usize> = (10..32).filter(|r| ![18, 28].contains(r)).collect();
    let marks: String = marked
        .iter()
        .map(|r| format!("        li x{r}, {}\n", 1000 + r))
        .collect();
    let original = source("09_timer_irq_soc");
    let src = original
        .replace(".eqv PERIODO,    400000", ".eqv PERIODO, 30000")
        .replacen("main:\n", &format!("main:\n{marks}"), 1);
    for mut s in machines(&src) {
        let sp = s.arch().regs[2];
        for _ in 0..3 {
            frame(&mut s);
        }
        // El fotograma se confirma dentro del manejador: se le deja volver.
        run(&mut s, 2_000);
        for r in &marked {
            assert_eq!(s.arch().regs[*r], 1000 + *r as u32, "x{r}");
        }
        assert_eq!(s.arch().regs[2], sp, "sp");
    }
}

/// `mtimecmp` es de 64 bits: el programa sigue a su ritmo cuando la mitad baja da la vuelta.
#[test]
fn timer_demo_crosses_32_bits() {
    let src = source("09_timer_irq_soc").replace(".eqv PERIODO,    400000", ".eqv PERIODO, 60000");
    let [mut s, ..] = machines(&src);
    frame(&mut s);
    s.with_soc(|soc| {
        soc.write(0x0200_BFF8, 4, 0xFFFF_0000);
        soc.write(0x0200_4000, 4, 0xFFFF_8000);
    });
    run(&mut s, 0x8000 + 4 * 60_000 + 30_000);
    // La de 0xFFFF8000 y las cuatro siguientes, una por periodo.
    assert_eq!(s.metrics().traps_taken, 1 + 5);
}

#[test]
fn uart_console_answers_commands() {
    for mut s in machines(source("10_uart_console_soc")) {
        run(&mut s, 60_000);
        let log = |s: &Simulator| String::from_utf8(s.arch().sys.soc.uart_log().to_vec()).unwrap();
        assert!(log(&s).contains("Consola UART") && log(&s).ends_with("> "));
        let mut send = |text: &str| {
            let before = log(&s).len();
            s.with_soc(|soc| soc.uart_receive(text.as_bytes()));
            run(&mut s, 200_000);
            let soc = &s.arch().sys.soc;
            (
                log(&s)[before..].to_owned(),
                soc.leds(),
                soc.screen().to_vec(),
            )
        };
        assert_eq!(send("1").1, 0xFFFF);
        let (out, leds, _) = send("0");
        assert_eq!((out.as_str(), leds), ("LEDs apagados\n> ", 0));
        assert_eq!(send("hola\n").0, "hola\n");
        let (out, _, screen) = send("p");
        assert!(out.starts_with("Degradado"));
        assert_eq!(
            (screen[0], screen[63], screen[4095]),
            (0x0000FF, 0xFC0081, 0xFCFC03)
        );
        let (_, _, screen) = send("c");
        assert!(screen.iter().all(|p| *p == 0));
    }
}
