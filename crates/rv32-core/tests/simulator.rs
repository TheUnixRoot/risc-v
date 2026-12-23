//! Fachada: pasos atrás, breakpoints, reinicio y configuración en caliente.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{Mode, PredictorKind, SimConfig};
use rv32_core::examples;
use rv32_core::machine::Halt;
use rv32_core::memory::TEXT_BASE;
use rv32_core::simulator::{Burst, Simulator, StopReason};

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

#[test]
fn fast_bursts_simulate_exactly_the_same() {
    let src =
        "la t0, h\ncsrw mtvec, t0\nli s0, 0x02004000\nli t0, 50\nsw t0, 0(s0)\nsw zero, 4(s0)\n\
        li t0, 0x80\ncsrw mie, t0\ncsrsi mstatus, 8\nli s1, 0x40040000\n\
        b: lw t1, 0(s1)\nadd s2, s2, t1\nsw s2, 0(sp)\nj b\n\
        h: csrr t2, time\naddi t2, t2, 90\nsw t2, 0(s0)\naddi s3, s3, 1\nmret";
    for mode in [Mode::Single, Mode::Pipeline] {
        let new = || Simulator::new(asm(src), full_hardware(mode)).unwrap();
        let (mut a, mut b) = (new(), new());
        a.run(30_000);
        let mut left = 30_000;
        while left > 0 {
            let fast = left % 2 == 0;
            let n = left.min(1777);
            let burst = Burst {
                max_cycles: n,
                fast,
                stop_on_frame_commit: false,
            };
            let from = b.arch().cycle;
            assert_eq!(b.run_burst(&burst, || true), StopReason::MaxCycles);
            left = left.saturating_sub(b.arch().cycle - from);
            if fast {
                assert_eq!(b.view().can_step_back, 0);
            }
        }
        // El monociclo puede pasarse unos ciclos por una penalización: se igualan los pasos.
        a.step(b.tick_count().saturating_sub(a.tick_count()));
        b.step(a.tick_count().saturating_sub(b.tick_count()));
        let strip = |s: &Simulator| {
            let mut v = serde_json::to_value(s.view()).unwrap();
            v["can_step_back"] = 0.into();
            if let Some(p) = v["pipeline"].as_object_mut() {
                p.remove("gantt");
            }
            v
        };
        assert_eq!(strip(&a), strip(&b));
        assert!(a.metrics().traps_taken > 100);
        // Tras una ráfaga rápida el historial vuelve a funcionar desde ahí.
        let burst = Burst {
            max_cycles: 500,
            fast: true,
            stop_on_frame_commit: false,
        };
        b.run_burst(&burst, || true);
        let here = b.arch().regs;
        b.step(100);
        assert_eq!(b.step_back(1000), 100);
        assert_eq!(b.arch().regs, here);
    }
}

#[test]
fn bursts_stop_at_frames_and_on_request() {
    let src =
        "li s0, 0x40004000\nb: li t0, 300\nw: addi t0, t0, -1\nbnez t0, w\nsw zero, 12(s0)\nj b";
    for mode in [Mode::Single, Mode::Pipeline] {
        let cfg = SimConfig {
            mode,
            ..Default::default()
        };
        let mut s = Simulator::new(asm(src), cfg).unwrap();
        let burst = Burst {
            max_cycles: 100_000,
            fast: true,
            stop_on_frame_commit: true,
        };
        for frame in 1..=3 {
            assert_eq!(s.run_burst(&burst, || true), StopReason::FrameCommit);
            assert_eq!(s.arch().sys.soc.frames(), frame);
        }
        assert!(s.arch().cycle < 5000);
        let burst = Burst {
            stop_on_frame_commit: false,
            ..burst
        };
        let mut calls = 0;
        let stop = s.run_burst(&burst, || {
            calls += 1;
            calls < 3
        });
        assert_eq!((stop, calls), (StopReason::MaxCycles, 3));
        assert!(s.arch().cycle < 10_000);
    }
}

fn engine(mode: Mode) -> SimConfig {
    SimConfig {
        mode,
        ..Default::default()
    }
}

#[test]
fn a_long_wfi_keeps_the_diagram_bounded() {
    let p = asm("li t0, 0x800\ncsrw mie, t0\nwfi\nli s0, 1");
    let mut s = Simulator::new(p, engine(Mode::Pipeline)).unwrap();
    assert_eq!(s.run(300_000), StopReason::MaxCycles);
    let gantt = s.view().pipeline.unwrap().gantt;
    assert_eq!(gantt.last_cycle, 300_000);
    assert!(gantt.rows.len() >= 3);
    for r in &gantt.rows {
        assert_eq!((r.start, r.cells.len()), (299_941, 60));
    }
    // Y retroceder sigue dando exactamente el mismo diagrama.
    let before = json(&s);
    s.step(70);
    assert_eq!(s.step_back(70), 70);
    assert_eq!(json(&s), before);
}

#[test]
fn a_breakpoint_on_wfi_stops_once() {
    let src = "la t0, h\ncsrw mtvec, t0\nli t0, 0x02004000\nli t1, 300\nsw t1, 0(t0)\n\
        sw zero, 4(t0)\nli t0, 0x80\ncsrw mie, t0\nw: wfi\nli s1, 1\nh: nop";
    let p = asm(src);
    for mode in [Mode::Single, Mode::Pipeline] {
        let mut s = Simulator::new(p.clone(), engine(mode)).unwrap();
        let pc = p.symbols["w"];
        s.set_breakpoints([pc]);
        assert_eq!(s.run(1000), StopReason::Breakpoint { pc });
        assert_eq!(s.run(1000), StopReason::Halted, "{mode:?}");
        assert!(s.arch().cycle > 300);
    }
}

#[test]
fn breakpoints_after_system_instructions_stop_before_side_effects() {
    let system = [
        "csrr t2, mscratch",
        "li a7, 11\nli a0, 65\necall",
        "li a7, 1\nwfi",
        "nop",
    ];
    for before in system {
        let src = format!(
            "li s0, 0x40030000\nli s1, 0x40020000\nli t1, 5\n{before}\n\
             x: sw t1, 0(s0)\nlw t3, 0(s0)\n{before}\ny: lw s5, 4(s1)\nli a7, 10\necall"
        );
        let p = asm(&src);
        for mode in [Mode::Single, Mode::Pipeline] {
            let mut s = Simulator::new(p.clone(), engine(mode)).unwrap();
            s.with_soc(|soc| soc.uart_receive(b"k"));
            let (x, y) = (p.symbols["x"], p.symbols["y"]);
            s.set_breakpoints([x, y]);
            assert_eq!(s.run(1000), StopReason::Breakpoint { pc: x });
            assert_eq!(s.arch().sys.soc.leds(), 0, "{mode:?} {before}");
            assert_eq!(s.run(1000), StopReason::Breakpoint { pc: y });
            assert_eq!(s.arch().sys.soc.leds(), 5);
            assert_eq!(
                s.arch().sys.soc.view().uart_rx_pending,
                1,
                "{mode:?} {before}"
            );
            assert_eq!(s.run(1000), StopReason::Halted);
            assert_eq!(s.arch().regs[21], b'k' as u32);
        }
    }
}

#[test]
fn an_interrupt_does_not_repeat_a_breakpoint() {
    for deadline in 40..80 {
        let src = format!(
            "la t0, h\ncsrw mtvec, t0\nli t0, 0x02004000\nli t1, {deadline}\nsw t1, 0(t0)\n\
             sw zero, 4(t0)\nli t0, 0x80\ncsrw mie, t0\nli s1, 40\ncsrsi mstatus, 8\n\
             b: addi s2, s2, 1\nx: addi s3, s3, 1\naddi s1, s1, -1\nbnez s1, b\n\
             csrw mtvec, zero\nli a7, 10\necall\n\
             h: li t0, 0x02004000\nli t1, -1\nsw t1, 0(t0)\nmret"
        );
        let p = asm(&src);
        for mode in [Mode::Single, Mode::Pipeline] {
            let mut s = Simulator::new(p.clone(), engine(mode)).unwrap();
            s.set_breakpoints([p.symbols["x"]]);
            let mut stops = 0;
            while s.run(10_000) != StopReason::Halted {
                stops += 1;
                assert_eq!(s.arch().regs[19], stops - 1, "{mode:?} {deadline}");
            }
            assert_eq!((stops, s.arch().regs[19]), (40, 40), "{mode:?} {deadline}");
            assert_eq!(s.metrics().traps_taken, 1);
        }
    }
}

#[test]
fn a_burst_without_cycles_keeps_the_history() {
    let p = asm("li t0, 1\nx: li t1, 2\nli a7, 10\necall");
    let burst = |max_cycles| Burst {
        max_cycles,
        fast: true,
        stop_on_frame_commit: false,
    };
    let mut s = Simulator::new(p, engine(Mode::Pipeline)).unwrap();
    s.step(3);
    let paused = json(&s);
    assert_eq!(s.run_burst(&burst(0), || true), StopReason::MaxCycles);
    assert_eq!((json(&s), s.view().can_step_back), (paused, 3));
    s.run(1000);
    let ended = (json(&s), s.view().can_step_back);
    assert_eq!(s.run_burst(&burst(100), || true), StopReason::Halted);
    assert_eq!((json(&s), s.view().can_step_back), ended);
}

#[test]
fn printing_long_strings_checks_the_time_more_often() {
    // Cada ecall recorre 64 KiB: hay que mirar el reloj en cada una, no cada mil.
    let src = "li a7, 64\nli a0, 1\nla a1, v\nli a2, 65536\nb: li a0, 1\necall\nj b\n\
        .data\nv: .space 65536";
    let mut s = Simulator::new(asm(src), engine(Mode::Single)).unwrap();
    let burst = Burst {
        max_cycles: 1000,
        fast: true,
        stop_on_frame_commit: false,
    };
    let mut checks = 0;
    s.run_burst(&burst, || {
        checks += 1;
        checks < 5
    });
    assert_eq!(checks, 5);
    assert!(s.arch().cycle < 30, "{}", s.arch().cycle);
}

#[test]
fn unaligned_access_across_contiguous_segments() {
    // El final de .data y el principio del heap son contiguos.
    let src = "li s0, 0x103FFFFE\nli t0, 0x11223344\nsw t0, 0(s0)\nlw t1, 0(s0)";
    for mode in [Mode::Single, Mode::Pipeline] {
        let mut cfg = engine(mode);
        cfg.allow_misaligned = true;
        let mut s = Simulator::new(asm(src), cfg).unwrap();
        s.run(1000);
        assert_eq!(s.halt(), Some(Halt::EndOfText));
        assert_eq!(s.arch().regs[6], 0x1122_3344);
        // Al final de la pila no hay nada contiguo.
        let mut s = Simulator::new(asm("lw t0, 2(sp)\nli t1, 0x7FFFFFFE\nlw t0, 0(t1)"), {
            let mut c = engine(mode);
            c.allow_misaligned = true;
            c
        })
        .unwrap();
        s.run(1000);
        assert!(matches!(s.halt(), Some(Halt::Trap { .. })));
    }
}
