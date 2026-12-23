//! Utilidades compartidas por los tests de integración.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use rv32_core::assembler::assemble;
use rv32_core::config::SimConfig;
use rv32_core::program::Program;
use rv32_core::single_cycle::SingleCycle;

pub fn asm(src: &str) -> Program {
    match assemble(src) {
        Ok(p) => p,
        Err(e) => panic!(
            "no ensambla:\n{}",
            e.iter().map(|e| format!("{e}\n")).collect::<String>()
        ),
    }
}

pub fn words(src: &str) -> Vec<u32> {
    asm(src).listing.iter().map(|l| l.raw).collect()
}

/// Ejecuta hasta el final en el motor de referencia.
pub fn run_single(p: &Program) -> SingleCycle {
    let mut m = SingleCycle::new(p, &SimConfig::default());
    for _ in 0..5_000_000 {
        if m.arch.halt.is_some() {
            return m;
        }
        m.tick();
    }
    panic!("el programa no termina");
}
