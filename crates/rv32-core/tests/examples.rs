//! Los ejemplos embebidos ensamblan y producen la salida esperada.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::{asm, run_single};
use rv32_core::examples::{all, find};
use rv32_core::machine::Halt;

fn check(id: &str, output: &str) {
    let m = run_single(&asm(find(id).expect("existe").source));
    assert_eq!(m.arch.halt, Some(Halt::Exit { code: 0 }), "{id}");
    assert_eq!(m.arch.console.text(), output, "{id}");
}

#[test]
fn catalogue_is_complete() {
    let ids: Vec<_> = all().iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), 6);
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
