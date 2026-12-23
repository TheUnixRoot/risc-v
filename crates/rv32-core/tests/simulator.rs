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
