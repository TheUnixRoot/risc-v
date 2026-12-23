//! Modo máquina: CSR, excepciones, interrupciones, `mret` y `wfi` en los dos motores.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{Mode, PredictorKind, SimConfig};
use rv32_core::machine::{Halt, Trap};
use rv32_core::memory::TEXT_BASE;
use rv32_core::pipeline::{CellState, Stage};
use rv32_core::simulator::{Simulator, StopReason};

fn cfg(mode: Mode) -> SimConfig {
    SimConfig {
        mode,
        ..Default::default()
    }
}
const MODES: [Mode; 2] = [Mode::Single, Mode::Pipeline];

fn finish(src: &str, mode: Mode) -> Simulator {
    let mut s = Simulator::new(asm(src), cfg(mode)).unwrap();
    assert_eq!(s.run(1_000_000), StopReason::Halted, "{mode:?}: {src}");
    s
}

/// Manejador que guarda causa, valor y dirección en a0-a2 y salta la instrucción.
fn with_handler(body: &str) -> String {
    format!(
        "la t0, h\ncsrw mtvec, t0\n{body}\nj fin\n\
         h: csrr a0, mcause\ncsrr a1, mtval\ncsrr a2, mepc\ncsrr a3, mstatus\n\
         addi t0, a2, 4\ncsrw mepc, t0\nmret\nfin: nop"
    )
}

#[test]
fn machine_csrs() {
    let src = "li t0, -1\n\
        csrw mstatus, t0\ncsrr s0, mstatus\ncsrwi mstatus, 0\ncsrr s1, mstatus\n\
        csrw mie, t0\ncsrr s2, mie\n\
        csrw mepc, t0\ncsrr s3, mepc\n\
        csrw mcause, t0\ncsrr s4, mcause\n\
        csrw mtval, t0\ncsrrci s5, mtval, 1\ncsrr s6, mtval\n\
        csrw mip, t0\ncsrr s7, mip\n\
        li t0, 0x00400103\ncsrw mtvec, t0\ncsrr s8, mtvec\ncsrwi mtvec, 0\n\
        csrsi mscratch, 5\ncsrr s9, mscratch";
    for mode in MODES {
        let s = finish(src, mode);
        let r = &s.arch().regs;
        // mstatus: solo MIE y MPIE; MPP siempre 3.
        assert_eq!((r[8], r[9]), (0x1888, 0x1800));
        assert_eq!((r[18], r[19], r[20]), (0x880, 0xFFFF_FFFC, u32::MAX));
        assert_eq!((r[21], r[22]), (u32::MAX, 0xFFFF_FFFE));
        assert_eq!((r[23], r[24], r[25]), (0, 0x0040_0100, 5));
    }
}

#[test]
fn exceptions_report_cause_value_and_pc() {
    for (body, cause, tval) in [
        (".word 0xFFFFFFFF", 2, 0xFFFF_FFFF),
        // CSR de solo lectura e inexistente: mtval es la instrucción.
        ("csrw cycle, t0", 2, 0xC002_9073),
        ("csrr t0, 0x7C0", 2, 0x7C00_22F3),
        ("lw t1, 1(sp)", 4, 0x7FFF_FFF1),
        ("lh t1, 3(zero)", 4, 3),
        ("sw t1, 2(sp)", 6, 0x7FFF_FFF2),
        ("lw t1, 16(zero)", 5, 16),
        ("sw t1, 0(t0)", 7, 0), // .text es de solo lectura; ver abajo
        ("ecall", 11, 0),
    ] {
        for mode in MODES {
            let s = finish(&with_handler(&format!("li s0, 7\n{body}\nli s1, 9")), mode);
            let r = &s.arch().regs;
            let ctx = format!("{body} {mode:?}");
            assert_eq!(r[10], cause, "{ctx}");
            let tval = if cause == 7 {
                s.program().symbols["h"]
            } else {
                tval
            };
            assert_eq!(r[11], tval, "{ctx}");
            assert_eq!(r[12], TEXT_BASE + 16, "{ctx}");
            // Las anteriores se completan y, tras saltarla, sigue la siguiente.
            assert_eq!((r[8], r[9]), (7, 9), "{ctx}");
            assert_eq!(s.metrics().traps_taken, 1);
        }
    }
}

#[test]
fn bad_jumps_trap_too() {
    for (target, cause) in [("2", 0), ("0x1000", 1)] {
        let src = format!(
            "la t0, h\ncsrw mtvec, t0\nla s1, fin\nli s0, {target}\nli ra, 5\njalr ra, s0, 0\n\
             h: csrr a0, mcause\ncsrr a1, mtval\ncsrr a2, mepc\ncsrw mepc, s1\nmret\nli a3, 1\nfin: nop"
        );
        for mode in MODES {
            let s = finish(&src, mode);
            let r = &s.arch().regs;
            assert_eq!(r[10], cause);
            assert_eq!(r[13], 0);
            if cause == 0 {
                // No alineado: falla el propio salto y no escribe ra.
                assert_eq!((r[11], r[1]), (2, 5));
            } else {
                // Destino sin código: falla la búsqueda, con el salto ya retirado.
                assert_eq!((r[11], r[12]), (0x1000, 0x1000));
            }
        }
    }
}

#[test]
fn ecall_depends_on_mtvec() {
    let body = "li a7, 1\nli a0, 42\necall";
    for mode in MODES {
        // Sin manejador: servicio de RARS.
        let s = finish(body, mode);
        assert_eq!(s.arch().console.text(), "42");
        assert_eq!(s.metrics().traps_taken, 0);
        // Con manejador: excepción 11, sin consola y sin que ecall cuente como retirada.
        let s = finish(&with_handler(body), mode);
        assert_eq!(s.arch().console.text(), "");
        assert_eq!(s.arch().regs[10], 11);
        let retired = finish(&with_handler(""), mode).arch().instret;
        // la(2) + csrw + j + nop frente a esas + 2 li + 7 del manejador.
        assert_eq!((retired, s.arch().instret), (5, 5 + 2 + 7));
        // Al volver a poner mtvec a 0 se recupera el comportamiento original.
        let s = finish(
            &with_handler(&format!(
                "ecall\ncsrwi mtvec, 0\n{body}\nli a7, 10\necall\nli s0, 1"
            )),
            mode,
        );
        assert_eq!(s.arch().console.text(), "42");
        assert_eq!(s.halt(), Some(Halt::Exit { code: 0 }));
        assert_eq!(s.arch().regs[8], 0);
    }
}

#[test]
fn trap_and_mret_update_mstatus() {
    let body = |enable: &str| with_handler(&format!("{enable}\necall\ncsrr a4, mstatus"));
    for mode in MODES {
        let s = finish(&body("csrwi mstatus, 8"), mode);
        // En el manejador: MIE=0, MPIE=1. Al volver: MIE=1, MPIE=1.
        assert_eq!((s.arch().regs[13], s.arch().regs[14]), (0x1880, 0x1888));
        let s = finish(&body("csrwi mstatus, 0"), mode);
        assert_eq!((s.arch().regs[13], s.arch().regs[14]), (0x1800, 0x1880));
    }
}

#[test]
fn a_handler_that_cannot_run_stops_the_program() {
    for mode in MODES {
        // mtvec apunta a memoria sin código.
        let mut s = Simulator::new(asm("li t0, 0x1000\ncsrw mtvec, t0\necall"), cfg(mode)).unwrap();
        assert_eq!(s.run(1000), StopReason::Halted);
        assert!(matches!(
            s.halt(),
            Some(Halt::Trap {
                pc: 0x1000,
                trap: Trap::Memory(_)
            })
        ));
        // Interrupción sin manejador instalado.
        let src = "li t0, 0x02004000\nsw zero, 0(t0)\nsw zero, 4(t0)\nli t0, 0x80\ncsrw mie, t0\ncsrsi mstatus, 8\nb: j b";
        let mut s = Simulator::new(asm(src), cfg(mode)).unwrap();
        assert_eq!(s.run(1000), StopReason::Halted);
        assert!(matches!(s.halt(), Some(Halt::Trap { pc: 0, .. })));
    }
}

/// Temporizador a `delay` ciclos y bucle; el manejador anota causa y `mepc` y lo desactiva.
fn timer(delay: u32, body: &str) -> String {
    format!(
        "la t0, h\ncsrw mtvec, t0\nli s0, 0x02004000\nli t0, {delay}\nsw t0, 0(s0)\nsw zero, 4(s0)\n\
         li t0, 0x80\ncsrw mie, t0\n{body}\nj fin\n\
         h: csrr a0, mcause\ncsrr a1, mepc\nli a2, -1\nsw a2, 4(s0)\naddi a3, a3, 1\ncsrr a4, mip\nmret\nfin: nop"
    )
}

#[test]
fn timer_interrupt() {
    for mode in MODES {
        let s = finish(
            &timer(
                100,
                "csrsi mstatus, 8\nb: addi s1, s1, 1\nbeqz a3, b\nli s2, 3",
            ),
            mode,
        );
        let r = &s.arch().regs;
        assert_eq!((r[10], r[13], r[14]), (0x8000_0007, 1, 0));
        let b = s.program().symbols["b"];
        assert!((b..=b + 4).contains(&r[11]), "{:#x}", r[11]);
        assert_eq!((r[18], s.metrics().traps_taken), (3, 1));
        assert!(r[9] > 5);

        // Sin MIE queda pendiente en mip pero no interrumpe.
        let s = finish(&timer(1, "nop\nnop\ncsrr s1, mip"), mode);
        assert_eq!((s.arch().regs[9], s.metrics().traps_taken), (0x80, 0));
    }
}

#[test]
fn enabling_with_a_pending_interrupt_takes_it_at_once() {
    for mode in MODES {
        let s = finish(&timer(1, "nop\ncsrsi mstatus, 8\nx: li s1, 1"), mode);
        // La siguiente a csrsi es la interrumpida, y se ejecuta al volver.
        assert_eq!(s.arch().regs[11], s.program().symbols["x"]);
        assert_eq!(s.arch().regs[9], 1);
    }
}

#[test]
fn external_interrupt_has_priority() {
    let src = timer(1, "li t0, 0x880\ncsrw mie, t0\nnop\ncsrsi mstatus, 8\nnop");
    for mode in MODES {
        let mut s = Simulator::new(asm(&src), cfg(mode)).unwrap();
        s.with_soc(|soc| soc.uart_receive(b"a"));
        for _ in 0..500 {
            s.step(1);
            if s.metrics().traps_taken > 0 {
                break;
            }
        }
        assert_eq!(s.arch().csrs.mcause, 0x8000_000B);
        assert_eq!(s.view().soc.m_csrs.mip, 0x880);
    }
}

#[test]
fn wfi_waits_for_the_timer() {
    for mode in MODES {
        // Con MIE: se despierta, atiende la interrupción y sigue tras WFI.
        let s = finish(&timer(400, "csrsi mstatus, 8\nwfi\nx: li s1, 1"), mode);
        assert_eq!(s.arch().regs[11], s.program().symbols["x"]);
        assert_eq!(s.arch().regs[9], 1);
        assert!(s.arch().cycle >= 400);
        assert!(s.arch().instret < 40);
        // Sin MIE: se despierta y sigue sin entrar en el manejador.
        let s = finish(&timer(400, "wfi\nli s1, 1"), mode);
        assert!(s.arch().cycle >= 400);
        assert_eq!((s.arch().regs[9], s.metrics().traps_taken), (1, 0));
        // Sin nada habilitado no podría despertar: no espera.
        let s = finish("wfi\nli s1, 1", mode);
        assert_eq!((s.arch().regs[9], s.arch().instret), (1, 2));
        assert!(s.arch().cycle < 10);
    }
}

#[test]
fn endless_wfi_returns_control() {
    let src = "li t0, 0x800\ncsrw mie, t0\nwfi\nli s1, 1";
    for mode in MODES {
        let mut s = Simulator::new(asm(src), cfg(mode)).unwrap();
        assert_eq!(s.run(10_000), StopReason::MaxCycles);
        assert_eq!(s.arch().instret, 3);
        s.with_soc(|soc| soc.push_key(b'a'));
        assert_eq!(s.run(100), StopReason::Halted);
        assert_eq!(s.arch().regs[9], 1);
        if mode == Mode::Pipeline {
            assert!(s.metrics().cpi_stack.idle > 9_000);
        }
    }
}

#[test]
fn trap_cost_and_trace_in_the_pipeline() {
    let src = with_handler("nop\nnop\nnop\necall\nli s0, 1\nli s1, 1\nli s2, 1\nli s3, 1");
    let mut s = Simulator::new(asm(&src), cfg(Mode::Pipeline)).unwrap();
    while s.metrics().traps_taken == 0 {
        s.step(1);
    }
    let v = s.view().pipeline.unwrap();
    let redirect = v.redirect.unwrap();
    assert_eq!(redirect.stage, Stage::WB);
    assert_eq!(redirect.target, s.program().symbols["h"]);
    assert_eq!(v.stages[4].state, Some(CellState::WB));
    // Las cuatro más jóvenes se anulan en ese mismo ciclo.
    assert!(v.stages[..4]
        .iter()
        .all(|x| x.state == Some(CellState::Flush)));
    assert_eq!(s.arch().regs[8..10], [0, 0]);
    s.run(1000);
    let m = s.metrics();
    // ECALL (1 + 4 huecos) y MRET (4 huecos).
    assert_eq!(m.cpi_stack.trap, 9);
    assert_eq!(m.cycles, m.instructions_retired + m.cpi_stack.total() + 1);
}

#[test]
fn an_interrupt_waits_for_a_memory_access_in_progress() {
    // La tecla llega con cada fase posible de un fallo de L1D sobre un store y una carga.
    let src = ".data\nv: .word 1, 2, 3, 4, 5, 6, 7, 8\n.text\nla t0, h\ncsrw mtvec, t0\n\
        li t0, 0x800\ncsrw mie, t0\ncsrsi mstatus, 8\nla s0, v\n\
        lw s1, 0(s0)\nsw s1, 16(s0)\nlw s2, 16(s0)\naddi s2, s2, 1\nsw s2, 16(s0)\nlw s3, 4(s0)\nnop\nnop\nj fin\n\
        h: li a0, 0x40010000\nlw a1, 4(a0)\nadd a2, a2, a1\nmret\nfin: nop";
    let mut c = cfg(Mode::Pipeline);
    c.l1d.enabled = true;
    c.branch_predictor = PredictorKind::BtbTwoBit;
    for at in 0..70 {
        let mut s = Simulator::new(asm(src), c.clone()).unwrap();
        s.step(at);
        s.with_soc(|soc| soc.push_key(9));
        assert_eq!(s.run(10_000), StopReason::Halted);
        let r = &s.arch().regs;
        if s.metrics().traps_taken == 1 {
            assert_eq!(r[12], 9, "ciclo {at}");
        } else {
            assert!(at > 40, "ciclo {at}");
        }
        assert_eq!((r[9], r[18], r[19]), (1, 2, 2), "ciclo {at}");
        assert_eq!(s.arch().sys.peek(0x1000_0010, 4), 2);
    }
}

#[test]
fn breakpoints_and_step_back_inside_a_handler() {
    let src = timer(60, "csrsi mstatus, 8\nb: beqz a3, b\nli s2, 3");
    for mode in MODES {
        let p = asm(&src);
        let h = p.symbols["h"];
        let mut s = Simulator::new(p, cfg(mode)).unwrap();
        s.set_breakpoints([h]);
        assert_eq!(s.run(10_000), StopReason::Breakpoint { pc: h });
        assert_eq!(s.metrics().traps_taken, 1);
        assert_eq!(s.arch().regs[10], 0);
        let tick = s.tick_count();
        assert_eq!(s.run(10_000), StopReason::Halted);
        let end = (s.arch().regs, s.tick_count());
        // Cruza la interrupción hacia atrás y la repite igual.
        s.step_back(s.tick_count() - tick + 20);
        assert_eq!(s.metrics().traps_taken, 0);
        s.set_breakpoints([]);
        assert_eq!(s.run(10_000), StopReason::Halted);
        assert_eq!((s.arch().regs, s.tick_count()), end);
    }
}
