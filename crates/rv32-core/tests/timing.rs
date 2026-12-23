//! Tiempos calculados a mano sobre el diagrama de 5 etapas.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{CacheConfig, PredictorKind, SimConfig, WritePolicy};
use rv32_core::metrics::Metrics;
use rv32_core::pipeline::CellState::{self, *};
use rv32_core::pipeline::ForwardKind;
use rv32_core::simulator::{Simulator, StopReason};

const EXIT: &str = "\nli a7, 10\necall\n";

fn cfg(forwarding: bool, branch_predictor: PredictorKind) -> SimConfig {
    SimConfig {
        forwarding,
        branch_predictor,
        ..Default::default()
    }
}
fn sim(src: &str, c: &SimConfig) -> Simulator {
    Simulator::new(asm(&format!("{src}{EXIT}")), c.clone()).unwrap()
}
fn finish(src: &str, c: &SimConfig) -> Metrics {
    let mut s = sim(src, c);
    assert_eq!(s.run(100_000), StopReason::Halted);
    s.metrics()
}
/// Ciclos por encima del ideal `n + 4`.
fn extra(src: &str, c: &SimConfig) -> u64 {
    let m = finish(src, c);
    m.cycles - m.instructions_retired - 4
}
const NT: PredictorKind = PredictorKind::AlwaysNotTaken;

/// Celdas del Gantt de la instrucción número `n` (en orden de búsqueda) tras `cycles` ciclos.
fn cells(src: &str, c: &SimConfig, cycles: u64, n: usize) -> (u64, Vec<CellState>) {
    let mut s = sim(src, c);
    s.step(cycles);
    let row = s.view().pipeline.unwrap().gantt.rows[n].clone();
    (row.start, row.cells)
}

#[test]
fn ideal_pipeline_has_no_overhead() {
    let src = "li t0, 1\nli t1, 2\nli t2, 3\nli t3, 4";
    let m = finish(src, &cfg(false, NT));
    assert_eq!((m.cycles, m.instructions_retired), (10, 6));
    assert_eq!(
        cells(src, &cfg(false, NT), 8, 1),
        (2, vec![IF, ID, EX, MEM, WB])
    );
}

#[test]
fn raw_stalls_without_forwarding() {
    let c = cfg(false, NT);
    assert_eq!(extra("li t0, 1\nadd t1, t0, t0", &c), 2);
    assert_eq!(extra("li t0, 1\nnop\nadd t1, t0, t0", &c), 1);
    assert_eq!(extra("li t0, 1\nnop\nnop\nadd t1, t0, t0", &c), 0);
    assert_eq!(
        cells("li t0, 1\nadd t1, t0, t0", &c, 9, 1),
        (2, vec![IF, StallData, StallData, ID, EX, MEM, WB])
    );
    // La instrucción siguiente queda retenida en IF.
    assert_eq!(
        cells("li t0, 1\nadd t1, t0, t0", &c, 9, 2).1[..4],
        [StallData, StallData, IF, ID]
    );
}

#[test]
fn forwarding_removes_alu_stalls_but_not_load_use() {
    let c = cfg(true, NT);
    assert_eq!(extra("li t0, 1\nadd t1, t0, t0\nadd t2, t1, t0", &c), 0);
    let load = "mv t0, sp\nlw t1, 0(t0)\n";
    assert_eq!(extra(&format!("{load}add t2, t1, t1"), &c), 1);
    assert_eq!(extra(&format!("{load}nop\nadd t2, t1, t1"), &c), 0);
    assert_eq!(extra(&format!("{load}sw t1, 0(t0)"), &c), 1);
    let m = finish(&format!("{load}add t2, t1, t1"), &c);
    assert_eq!((m.load_use_stalls, m.data_stalls), (1, 1));
    // mv→lw (EX→EX) y lw→add por los dos operandos (MEM→EX).
    assert_eq!(m.forwarding_events, 3);
}

#[test]
fn active_forwarding_paths_are_reported() {
    let mut s = sim("li t0, 7\nadd t1, t0, zero\nadd t2, t0, t1", &cfg(true, NT));
    s.step(4); // add t1 en EX
    let f = s.view().pipeline.unwrap().forwards;
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].kind, f[0].operand, f[0].reg, f[0].value),
        (ForwardKind::ExEx, 1, 5, 7)
    );
    s.step(1); // add t2 en EX: t0 desde MEM/WB y t1 desde EX/MEM
    let f = s.view().pipeline.unwrap().forwards;
    assert_eq!(
        f.iter().map(|f| (f.kind, f.operand)).collect::<Vec<_>>(),
        [(ForwardKind::MemEx, 1), (ForwardKind::ExEx, 2)]
    );
}

#[test]
fn taken_branch_costs_two_cycles_when_not_predicted() {
    let src = "beqz zero, f\nli t0, 1\nli t1, 2\nf: nop";
    let c = cfg(true, NT);
    let m = finish(src, &c);
    assert_eq!(m.cycles - m.instructions_retired - 4, 2);
    assert_eq!((m.flushes, m.control_hazards), (2, 1));
    assert_eq!((m.branch_total, m.branch_mispredictions), (1, 1));
    assert_eq!(cells(src, &c, 7, 1), (2, vec![IF, Flush]));
    assert_eq!(cells(src, &c, 7, 2), (3, vec![Flush]));
    assert_eq!(cells(src, &c, 8, 3), (4, vec![IF, ID, EX, MEM, WB]));
    assert_eq!(extra("bnez zero, f\nnop\nf: nop", &c), 0);
}

#[test]
fn jump_cost_depends_on_where_the_target_is_known() {
    let jump = "j f\nnop\nnop\nf: nop";
    assert_eq!(extra(jump, &cfg(true, NT)), 2);
    assert_eq!(extra(jump, &cfg(true, PredictorKind::TwoBitSaturating)), 1);
    assert_eq!(extra(jump, &cfg(true, PredictorKind::BtbTwoBit)), 2);
}

#[test]
fn predictors_on_a_ten_iteration_loop() {
    // 9 saltos tomados y 1 no tomado.
    let src = "li t0, 10\nb: addi t0, t0, -1\nbnez t0, b";
    assert_eq!(extra(src, &cfg(true, NT)), 9 * 2);
    // Fallan la primera y la última (2 ciclos); las 8 restantes cuestan 1.
    assert_eq!(extra(src, &cfg(true, PredictorKind::OneBit)), 2 + 8 + 2);
    assert_eq!(
        extra(src, &cfg(true, PredictorKind::TwoBitSaturating)),
        2 + 8 + 2
    );
    // Con BTB los aciertos son gratis.
    assert_eq!(extra(src, &cfg(true, PredictorKind::BtbTwoBit)), 2 + 2);
}

#[test]
fn dcache_miss_freezes_the_pipeline() {
    let mut c = cfg(true, NT);
    c.l1d = CacheConfig {
        enabled: true,
        miss_penalty_cycles: 5,
        ..Default::default()
    };
    // Mismo bloque: un fallo y un acierto.
    let src = "lw t0, 0(sp)\nlw t1, 4(sp)";
    let m = finish(src, &c);
    assert_eq!(m.cycles - m.instructions_retired - 4, 5);
    assert_eq!((m.dcache_stalls, m.cpi_stack.cache_d), (5, 5));
    let mut expected = vec![IF, ID, EX];
    expected.extend([StallCache; 5]);
    expected.extend([MEM, WB]);
    assert_eq!(cells(src, &c, 12, 0), (1, expected));

    // Desalojar una línea sucia cuesta otra transferencia; write-through nunca la necesita.
    c.l1d.num_sets = 1;
    c.l1d.ways = 1;
    let dirty = "addi t0, sp, -64\nsw t1, 0(sp)\nlw t1, 0(t0)";
    assert_eq!(extra(dirty, &c), 5 + 10);
    c.l1d.write_policy = WritePolicy::WriteThrough;
    assert_eq!(extra(dirty, &c), 5 + 5);
    c.l1d.write_allocate = false;
    assert_eq!(extra(dirty, &c), 5);
}

/// Regresión clásica: durante un fallo de L1D la instrucción que está en WB se retira, y la
/// de EX tiene que capturar su resultado antes de perderlo.
#[test]
fn forwarding_survives_a_cache_stall() {
    let mut c = cfg(true, NT);
    c.l1d.enabled = true;
    let mut s = sim("li t0, 41\nlw t2, 0(sp)\naddi t1, t0, 1", &c);
    s.run(1000);
    assert_eq!(s.arch().regs[6], 42);
}

#[test]
fn icache_miss_only_holds_fetch() {
    let mut c = cfg(true, NT);
    c.l1i = CacheConfig {
        enabled: true,
        line_size_bytes: 16,
        miss_penalty_cycles: 6,
        ..Default::default()
    };
    // 6 instrucciones = 2 líneas: dos fallos.
    let m = finish("nop\nnop\nnop\nnop", &c);
    assert_eq!(m.cycles - m.instructions_retired - 4, 12);
    assert_eq!((m.icache_stalls, m.cpi_stack.cache_i), (12, 12));
}

#[test]
fn single_cycle_mode_charges_cache_penalties() {
    let mut c = SimConfig {
        mode: rv32_core::config::Mode::Single,
        ..Default::default()
    };
    assert_eq!(finish("nop\nnop", &c).cpi, Some(1.0));
    c.l1d.enabled = true;
    let m = finish("lw t0, 0(sp)", &c);
    assert_eq!((m.cycles, m.dcache_stalls), (3 + 10, 10));
}

#[test]
fn load_use_count_does_not_depend_on_operand_order() {
    let c = cfg(false, NT);
    let src = "lw t1, 0(sp)\nnop\nnop\nnop\nli t0, 5\nlw t1, 0(sp)\nadd t2, ";
    for operands in ["t0, t1", "t1, t0"] {
        let m = finish(&format!("{src}{operands}"), &c);
        assert_eq!((m.data_stalls, m.load_use_stalls), (2, 1), "{operands}");
    }
}

#[test]
fn squashed_branches_are_not_counted() {
    let mut s = Simulator::new(
        asm("li a7, 10\necall\nf: beqz zero, g\nnop\nnop\ng: ret"),
        cfg(true, NT),
    )
    .unwrap();
    assert_eq!(s.run(100), StopReason::Halted);
    let m = s.metrics();
    assert_eq!((m.instructions_retired, m.branch_total), (2, 0));
    assert_eq!(m.branch_accuracy, None);
}
