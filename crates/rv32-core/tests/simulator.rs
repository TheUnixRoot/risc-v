//! Fachada: pasos atrás, breakpoints, reinicio y configuración en caliente.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{Mode, PredictorKind, SimConfig};
use rv32_core::examples;
use rv32_core::machine::Halt;
use rv32_core::memory::TEXT_BASE;
use rv32_core::simulator::{Simulator, StopReason};

fn full_hardware(mode: Mode) -> SimConfig {
    let mut c = SimConfig {
        mode,
        branch_predictor: PredictorKind::BtbTwoBit,
        ..Default::default()
    };
    c.l1i.enabled = true;
    c.l1d.enabled = true;
    c.l1d.replacement = rv32_core::config::Replacement::Random;
    c
}

fn json(s: &Simulator) -> String {
    let mut v = serde_json::to_value(s.view()).unwrap();
    v["can_step_back"] = 0.into(); // depende del historial, no de la máquina
    v.to_string()
}

#[test]
fn step_back_restores_every_previous_state_exactly() {
    let p = asm(examples::find("05_quicksort_recursive").unwrap().source);
    for mode in [Mode::Single, Mode::Pipeline] {
        let mut s = Simulator::new(p.clone(), full_hardware(mode)).unwrap();
        let mut states = vec![json(&s)];
        while s.halt().is_none() {
            s.step(1);
            states.push(json(&s));
        }
        let last = states.len() - 1;
        assert!(last > 500);
        for t in (0..last).rev() {
            assert_eq!(s.step_back(1), 1);
            assert!(json(&s) == states[t], "tick {t}");
        }
        assert_eq!(s.step_back(1), 0);
        // Y hacia delante de nuevo, con saltos de tamaño variado.
        for n in [1, 63, 64, 65, 500] {
            s.step(n);
            assert!(json(&s) == states[s.tick_count() as usize]);
        }
        s.step_back(130);
        assert!(json(&s) == states[s.tick_count() as usize]);
    }
}

#[test]
fn history_is_bounded() {
    let mut s = Simulator::new(asm("b: addi t0, t0, 1\nj b"), SimConfig::default()).unwrap();
    assert_eq!(s.run(50_000), StopReason::MaxCycles);
    assert_eq!(s.tick_count(), 50_000);
    assert_eq!(s.view().can_step_back, 2000);
    assert_eq!(s.step_back(1_000_000), 2000);
    assert_eq!(s.tick_count(), 48_000);
}

#[test]
fn breakpoints_stop_once_per_visit() {
    let p = asm("li t0, 3\nb: addi t0, t0, -1\nbnez t0, b\nli t1, 1\nli a7, 10\necall\nli t2, 9");
    for mode in [Mode::Single, Mode::Pipeline] {
        let cfg = SimConfig {
            mode,
            ..Default::default()
        };
        let mut s = Simulator::new(p.clone(), cfg).unwrap();
        let pc = p.symbols["b"];
        // El tercero está en el camino erróneo del salto y tras exit: no debe saltar ahí.
        s.set_breakpoints([pc, TEXT_BASE + 12, TEXT_BASE + 24]);
        for _ in 0..3 {
            assert_eq!(s.run(1000), StopReason::Breakpoint { pc });
        }
        assert_eq!(s.arch().regs[6], 0);
        assert_eq!(s.run(1000), StopReason::Breakpoint { pc: TEXT_BASE + 12 });
        assert_eq!(s.run(1000), StopReason::Halted);
        assert_eq!(s.halt(), Some(Halt::Exit { code: 0 }));
    }
}

#[test]
fn breakpoint_at_the_entry_point() {
    for mode in [Mode::Single, Mode::Pipeline] {
        let cfg = SimConfig {
            mode,
            ..Default::default()
        };
        let mut s = Simulator::new(asm("li t0, 1\nli t1, 2"), cfg).unwrap();
        s.set_breakpoints([TEXT_BASE]);
        assert_eq!(s.run(100), StopReason::Breakpoint { pc: TEXT_BASE });
        assert_eq!(s.arch().instret, 0);
        assert_eq!(s.run(100), StopReason::Halted);
        s.reset();
        assert_eq!(s.run(100), StopReason::Breakpoint { pc: TEXT_BASE });
    }
}

#[test]
fn ebreak_pauses_and_resumes() {
    for mode in [Mode::Single, Mode::Pipeline] {
        let cfg = SimConfig {
            mode,
            ..Default::default()
        };
        let mut s = Simulator::new(asm("li t0, 1\nebreak\nli t0, 2"), cfg).unwrap();
        assert_eq!(s.run(100), StopReason::Ebreak);
        assert_eq!(s.arch().regs[5], 1);
        assert_eq!(s.run(100), StopReason::Halted);
        assert_eq!(s.arch().regs[5], 2);
    }
}

#[test]
fn reset_and_reconfigure() {
    let p = asm(examples::find("04_cache_row_vs_col").unwrap().source);
    let mut s = Simulator::new(p, SimConfig::default()).unwrap();
    let initial = json(&s);
    s.set_breakpoints([]);
    s.run(5000);
    s.reset();
    assert_eq!(json(&s), initial);

    s.run(5000);
    s.set_config(full_hardware(Mode::Pipeline)).unwrap();
    assert_eq!(s.tick_count(), 0);
    let mut bad = SimConfig::default();
    bad.l1d.num_sets = 3;
    assert!(s.set_config(bad).unwrap_err().contains("potencia de 2"));
    assert_eq!(s.config(), &full_hardware(Mode::Pipeline));
}

#[test]
fn finished_programs_do_not_advance() {
    let mut s = Simulator::new(asm("li a7, 10\necall"), SimConfig::default()).unwrap();
    assert_eq!(s.run(100), StopReason::Halted);
    let t = s.tick_count();
    assert_eq!(s.step(5), 0);
    assert_eq!((s.run(100), s.tick_count()), (StopReason::Halted, t));
}

/// Todas las paradas hasta el final, en orden.
fn stops(program: &str, mode: Mode, breakpoints: &[u32]) -> Vec<StopReason> {
    let cfg = SimConfig {
        mode,
        ..Default::default()
    };
    let mut s = Simulator::new(asm(program), cfg).unwrap();
    s.set_breakpoints(breakpoints.iter().map(|n| TEXT_BASE + 4 * n));
    let mut out = vec![];
    while out.last() != Some(&StopReason::Halted) {
        out.push(s.run(1000));
        assert!(out.len() < 100);
    }
    out
}

#[test]
fn pipeline_stops_match_program_order() {
    for (program, breakpoints) in [
        // Tras una instrucción que provoca una excepción no hay parada.
        ("li t0, 1\nsw t0, 0(zero)\nli t1, 2\nli t2, 3", &[2][..]),
        ("nop\nlw t0, 1(sp)\nli t1, 2\nli t2, 3", &[2, 3]),
        (".word 0\nli t1, 2\nli t2, 3", &[1, 2]),
        ("csrw cycle, t0\nli t1, 2\nli t2, 3", &[1, 2]),
        ("li a7, 999\necall\nli t1, 2\nli t2, 3", &[2, 3]),
        // Un acceso correcto no la retrasa ni la pierde.
        ("lw t0, 0(sp)\nli t1, 2\nli t2, 3", &[1, 2]),
        // EBREAK se anuncia antes que lo que viene detrás.
        ("li t0, 1\nebreak\nli t1, 2\nnop\nnop", &[1, 2, 3]),
    ] {
        assert_eq!(
            stops(program, Mode::Pipeline, breakpoints),
            stops(program, Mode::Single, breakpoints),
            "{program}"
        );
    }
}

#[test]
fn editing_breakpoints_keeps_the_ones_already_reached() {
    let p = asm("li a7, 1\necall\nli t0, 1\nli t1, 2\nli t2, 3\nli a7, 10\necall");
    let mut s = Simulator::new(p, SimConfig::default()).unwrap();
    let (a, b) = (TEXT_BASE + 8, TEXT_BASE + 12);
    s.set_breakpoints([a, b]);
    assert_eq!(s.run(100), StopReason::Breakpoint { pc: a });
    s.set_breakpoints([b]);
    assert_eq!(s.run(100), StopReason::Breakpoint { pc: b });
    assert_eq!(s.run(100), StopReason::Halted);
}
