//! Invariante de oro: el hardware simulado cambia los tiempos, nunca los resultados.
//!
//! Cada programa se ejecuta en monociclo (referencia) y en el pipeline con muchas
//! configuraciones. Registros, consola, motivo de parada, instrucciones retiradas y memoria
//! final tras volcar L1D deben coincidir bit a bit.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{
    CacheConfig, L2Config, Mode, PredictorKind, Replacement, SimConfig, WritePolicy,
};
use rv32_core::examples;
use rv32_core::isa::{Instr, Op};
use rv32_core::machine::Halt;
use rv32_core::memory::{DATA_BASE, TEXT_BASE};
use rv32_core::program::Program;
use rv32_core::simulator::{Simulator, StopReason};

const LIMIT: u64 = 20_000_000;

fn cache(write_policy: WritePolicy) -> CacheConfig {
    CacheConfig {
        enabled: true,
        num_sets: 4,
        ways: 2,
        line_size_bytes: 16,
        replacement: Replacement::Lru,
        write_policy,
        write_allocate: write_policy == WritePolicy::WriteBack,
        miss_penalty_cycles: 7,
    }
}

fn pipeline(forwarding: bool, branch_predictor: PredictorKind) -> SimConfig {
    SimConfig {
        mode: Mode::Pipeline,
        forwarding,
        branch_predictor,
        ..Default::default()
    }
}

fn cached(p: WritePolicy) -> SimConfig {
    SimConfig {
        l1i: cache(p),
        l1d: cache(p),
        ..pipeline(true, PredictorKind::AlwaysNotTaken)
    }
}

/// Las seis configuraciones exigidas; la primera es la referencia.
fn required_configs() -> Vec<(&'static str, SimConfig)> {
    use PredictorKind::*;
    vec![
        (
            "monociclo",
            SimConfig {
                mode: Mode::Single,
                ..Default::default()
            },
        ),
        ("sin forwarding", pipeline(false, AlwaysNotTaken)),
        ("con forwarding", pipeline(true, AlwaysNotTaken)),
        ("forwarding + 2 bits", pipeline(true, TwoBitSaturating)),
        ("write-through", cached(WritePolicy::WriteThrough)),
        ("write-back", cached(WritePolicy::WriteBack)),
    ]
}

/// L2 pequeña, para que también desaloje, bajo L1 con cada política.
fn l2_configs() -> Vec<(&'static str, SimConfig)> {
    use WritePolicy::*;
    let l2 = |write_policy, line_size_bytes| L2Config {
        enabled: true,
        num_sets: 4,
        ways: 2,
        line_size_bytes,
        write_policy,
        ..Default::default()
    };
    let with = |l2, l1| SimConfig { l2, ..cached(l1) };
    vec![
        ("L1 wb + L2 wb", with(l2(WriteBack, 32), WriteBack)),
        ("L1 wt + L2 wb", with(l2(WriteBack, 32), WriteThrough)),
        ("L1 wb + L2 wt", with(l2(WriteThrough, 32), WriteBack)),
        ("línea de L2 menor", with(l2(WriteBack, 8), WriteBack)),
        (
            "solo L2",
            SimConfig {
                l2: l2(WriteBack, 16),
                ..pipeline(true, PredictorKind::AlwaysNotTaken)
            },
        ),
    ]
}

fn random_l2(r: &mut Rng) -> L2Config {
    L2Config {
        enabled: r.below(3) > 0,
        num_sets: r.pick(&[1, 2, 4, 32]),
        ways: r.pick(&[1, 2, 3, 8]),
        line_size_bytes: r.pick(&[4, 16, 32, 128]),
        replacement: r.pick(&[Replacement::Lru, Replacement::Fifo, Replacement::Random]),
        write_policy: r.pick(&[WritePolicy::WriteThrough, WritePolicy::WriteBack]),
        hit_penalty_cycles: r.pick(&[0, 1, 4]),
        ram_miss_penalty_cycles: r.pick(&[0, 1, 17]),
    }
}

struct Rng(u32);
impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % n
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u32) as usize]
    }
}

fn random_cache(r: &mut Rng) -> CacheConfig {
    CacheConfig {
        enabled: r.below(4) > 0,
        num_sets: r.pick(&[1, 2, 4, 16]),
        ways: r.pick(&[1, 2, 3, 4]),
        line_size_bytes: r.pick(&[4, 8, 16, 64]),
        replacement: r.pick(&[Replacement::Lru, Replacement::Fifo, Replacement::Random]),
        write_policy: r.pick(&[WritePolicy::WriteThrough, WritePolicy::WriteBack]),
        write_allocate: r.below(2) == 0,
        miss_penalty_cycles: r.pick(&[0, 1, 2, 3, 13]),
    }
}

fn random_config(r: &mut Rng) -> SimConfig {
    use PredictorKind::*;
    SimConfig {
        mode: if r.below(6) == 0 {
            Mode::Single
        } else {
            Mode::Pipeline
        },
        forwarding: r.below(3) > 0,
        branch_predictor: r.pick(&[AlwaysNotTaken, OneBit, TwoBitSaturating, BtbTwoBit]),
        l1i: random_cache(r),
        l1d: random_cache(r),
        l2: random_l2(r),
        allow_misaligned: false,
    }
}

#[derive(PartialEq)]
struct Outcome {
    regs: [u32; 32],
    console: Vec<u8>,
    halt: Halt,
    instret: u64,
    memory: Vec<(u32, Vec<u8>)>,
}

fn run(p: &Program, cfg: &SimConfig) -> (Outcome, Simulator) {
    let mut s = Simulator::new(p.clone(), cfg.clone()).unwrap();
    while s.run(LIMIT) != StopReason::Halted {
        assert!(s.arch().cycle < LIMIT, "no termina");
    }
    let m = s.metrics();
    if cfg.mode == Mode::Pipeline {
        let killed = !matches!(s.halt(), Some(Halt::Exit { .. })) as u64;
        assert_eq!(
            m.cycles,
            m.instructions_retired + m.cpi_stack.total() + killed,
            "la pila de CPI no cuadra: {m:?}"
        );
        assert_eq!(m.cpi_stack.startup, 4.min(m.cycles));
    }

    // La vista coherente ya debe mostrar el contenido correcto antes del volcado.
    let coherent: Vec<(u32, u32)> = s
        .arch()
        .sys
        .recent_writes()
        .map(|w| (w.addr & !3, s.arch().sys.peek(w.addr & !3, 4)))
        .collect();
    s.flush_caches();
    for (addr, v) in coherent {
        assert_eq!(s.arch().sys.ram.read_u32(addr), v);
    }
    let a = s.arch();
    let out = Outcome {
        regs: a.regs,
        console: a.console.bytes().to_vec(),
        halt: a.halt.unwrap(),
        instret: a.instret,
        memory: a.sys.ram.nonzero_pages(),
    };
    (out, s)
}

fn assert_same(name: &str, p: &Program, configs: &[(&str, SimConfig)]) {
    let (reference, _) = run(p, &configs[0].1);
    for (label, cfg) in &configs[1..] {
        let (got, _) = run(p, cfg);
        let ctx = format!("{name} / {label}: {cfg:?}");
        assert_eq!(got.halt, reference.halt, "parada: {ctx}");
        assert_eq!(got.instret, reference.instret, "instret: {ctx}");
        assert_eq!(got.regs, reference.regs, "registros: {ctx}");
        assert_eq!(got.console, reference.console, "consola: {ctx}");
        assert!(got.memory == reference.memory, "memoria: {ctx}");
        assert!(got == reference);
    }
}

fn hazard_battery() -> Vec<(&'static str, &'static str)> {
    vec![
        ("raw_encadenado", "li t0, 1\nadd t0, t0, t0\nadd t0, t0, t0\nadd t1, t0, t0\nadd t0, t1, t0\nsub t0, t0, t1"),
        ("doble_productor", "li t0, 1\nli t0, 2\nadd t1, t0, t0\nli t0, 3\nli t0, 4\nnop\nadd t2, t0, t0"),
        ("x0_no_se_adelanta", "li t0, 5\nadd zero, t0, t0\nadd t1, zero, zero\naddi zero, t0, 1\nadd t2, zero, t0"),
        ("load_use", ".data\nv: .word 7, 9\n.text\nla t0, v\nlw t1, 0(t0)\nadd t2, t1, t1\nlw t1, 4(t0)\nsw t1, 0(t0)\nlw t3, 0(t0)\nbeq t3, t1, ok\nli t4, 1\nok: lw t5, 0(t0)\naddi t0, t5, 0"),
        ("puntero_encadenado", ".data\na: .word b\nb: .word c\nc: .word a\n.text\nla t0, a\nlw t0, 0(t0)\nlw t0, 0(t0)\nlw t0, 0(t0)\nlw t0, 0(t0)\nsw t0, 0(t0)\nlw t1, 0(t0)"),
        ("salto_depende_de_carga", ".data\nn: .word 5\n.text\nla t0, n\nb: lw t1, 0(t0)\naddi t1, t1, -1\nsw t1, 0(t0)\nlw t2, 0(t0)\nbnez t2, b\nli t3, 9"),
        ("saltos_consecutivos", "li t0, 3\nli t1, 0\na: addi t1, t1, 1\nbeq t1, t0, f\nbne t1, t0, a\nli t2, 1\nf: beqz zero, g\nli t2, 2\ng: beqz zero, h\nli t2, 3\nh: jal t3, i\nli t2, 4\ni: jal t4, k\nk: nop"),
        ("camino_erroneo_sin_efectos", ".data\nv: .word 1, 2\n.text\nla t0, v\nli t1, 1\nbeqz zero, ok\nsw t1, 4(t0)\nli a7, 1\necall\n.word 0\nok: lw t2, 4(t0)"),
        ("camino_erroneo_con_excepcion", "beqz zero, ok\nlw t0, 0(zero)\n.word 0xFFFFFFFF\nok: li t1, 1\nj fin\n.word 0\nfin: li t2, 3"),
        ("jalr_con_dependencias", "la t0, f\njalr ra, t0, 0\nadd t2, a0, ra\nj fin\nf: li a0, 4\nmv t3, ra\njr t3\nfin: nop"),
        ("stores_solapados", ".data\nv: .word 0\n.text\nla t0, v\nli t1, 0x11223344\nsw t1, 0(t0)\nsb t1, 3(t0)\nsh t1, 1-1(t0)\nlw t2, 0(t0)\nlb t3, 3(t0)\nlhu t4, 2(t0)"),
        ("ecall_y_a0", "li a7, 9\nli a0, 64\necall\nmv t0, a0\nadd t1, a0, a0\nli a0, 0\necall\nsub t2, a0, t0\nli a7, 1\nmv a0, t2\necall\naddi a0, a0, 1\necall"),
        ("ecall_imprime_store_reciente", ".data\nb: .space 8\n.text\nla a0, b\nli t0, 'h'\nsb t0, 0(a0)\nli t0, 'i'\nli a7, 4\nsb t0, 1(a0)\necall\nsb zero, 0(a0)\necall\nli t0, 'z'\nsb t0, 0(a0)"),
        ("csr", "li t0, 12\ncsrw mscratch, t0\ncsrr t1, mscratch\nadd t2, t1, t1\ncsrrs t3, mscratch, t2\ncsrrc t4, mscratch, t0\ncsrr t5, mscratch\nrdinstret s0\nrdinstret s1\nsub s1, s1, s0\nnop\nrdinstret s2\ncsrrwi zero, mscratch, 3\ncsrrci t6, mscratch, 1"),
        ("exit_mata_a_las_siguientes", ".data\nv: .word 5\n.text\nla t0, v\nli a0, 3\nli a7, 93\necall\nsw a0, 0(t0)\nli a0, 9\nli a7, 1\necall"),
        ("excepcion_precisa_en_carga", ".data\nv: .word 5\n.text\nla t0, v\nli t1, 8\nlw t2, 1(t0)\nsw t1, 0(t0)\nli t3, 1"),
        ("excepcion_precisa_en_store", ".data\nv: .word 5\n.text\nla t0, v\nli t1, 8\nsw t1, 0(t0)\nsw t1, 0(zero)\nsw zero, 0(t0)"),
        ("ilegal", "li t0, 1\n.word 0\nli t0, 2"),
        ("salto_no_alineado", "la t0, a\njalr ra, t0, 2\na: li t1, 1\nli t2, 2"),
        ("salto_fuera_del_codigo", "li t0, 0x100\njr t0\nli t1, 1"),
        ("ecall_desconocido", "li a7, 999\necall\nli t0, 1"),
        ("csr_ilegal", "li t0, 1\ncsrw cycle, t0\nli t0, 2"),
        ("ebreak_no_termina", "li t0, 1\nebreak\nadd t0, t0, t0\nebreak\nadd t0, t0, t0"),
        ("fin_sin_exit", "li t0, 1"),
        ("vacio", ""),
        ("mul_div", "li t0, -7\nli t1, 2\nmul t2, t0, t1\ndiv t3, t2, t0\nrem t4, t0, t3\nmulhu t5, t4, t0\ndivu t6, t5, zero\nremu a0, t6, zero"),
    ]
}

#[test]
fn golden_examples_and_hazard_battery() {
    let mut configs = required_configs();
    assert_eq!(configs.len(), 6);
    configs.extend(l2_configs());
    // Los del SoC no terminan: se comparan en tests/examples.rs.
    for e in examples::all().into_iter().filter(|e| !e.soc) {
        assert_same(e.id, &asm(e.source), &configs);
    }
    for (name, src) in hazard_battery() {
        assert_same(name, &asm(src), &configs);
    }
}

#[test]
fn golden_with_random_hardware() {
    let mut r = Rng(0xC0FF_EE01);
    let programs: Vec<(String, Program)> = hazard_battery()
        .into_iter()
        .map(|(n, s)| (n.to_owned(), asm(s)))
        .chain(
            ["01_fibonacci", "05_quicksort_recursive"]
                .map(|n| (n.to_owned(), asm(examples::find(n).unwrap().source))),
        )
        .collect();
    for (name, p) in &programs {
        let mut configs = vec![required_configs().remove(0)];
        configs.extend((0..25).map(|_| ("aleatoria", random_config(&mut r))));
        assert_same(name, p, &configs);
    }
}

/// Programa aleatorio: bucle con pocas variables (muchos riesgos), saltos hacia delante,
/// accesos a una zona pequeña de memoria (muchos conflictos de caché) y ecalls.
fn random_program(r: &mut Rng) -> Vec<u32> {
    const VARS: [u8; 6] = [5, 6, 7, 28, 29, 10];
    const ALU_R: [Op; 18] = [
        Op::Add,
        Op::Sub,
        Op::Sll,
        Op::Slt,
        Op::Sltu,
        Op::Xor,
        Op::Srl,
        Op::Sra,
        Op::Or,
        Op::And,
        Op::Mul,
        Op::Mulh,
        Op::Mulhsu,
        Op::Mulhu,
        Op::Div,
        Op::Divu,
        Op::Rem,
        Op::Remu,
    ];
    const BRANCH: [Op; 6] = [Op::Beq, Op::Bne, Op::Blt, Op::Bge, Op::Bltu, Op::Bgeu];
    const LOADS: [(Op, i32); 5] = [
        (Op::Lw, 4),
        (Op::Lh, 2),
        (Op::Lhu, 2),
        (Op::Lb, 1),
        (Op::Lbu, 1),
    ];
    const STORES: [(Op, i32); 3] = [(Op::Sw, 4), (Op::Sh, 2), (Op::Sb, 1)];
    let i = Instr::new;
    // s0 = base de datos, s1 = contador del bucle, t0..: variables.
    let mut code = vec![
        i(Op::Lui, 8, 0, 0, DATA_BASE as i32),
        i(Op::Addi, 9, 0, 0, 1 + r.below(6) as i32),
    ];
    for v in VARS {
        code.push(i(Op::Lui, v, 0, 0, (r.below(1 << 20) << 12) as i32));
        code.push(i(Op::Addi, v, v, 0, r.below(4096) as i32 - 2048));
    }
    let top = code.len();
    let body = 20 + r.below(60) as usize;
    while code.len() < top + body {
        let (d, a, b) = (r.pick(&VARS), r.pick(&VARS), r.pick(&VARS));
        match r.below(20) {
            0..=6 => code.push(i(r.pick(&ALU_R), d, a, b, 0)),
            7..=8 => {
                let imm = r.below(4096) as i32 - 2048;
                code.push(i(
                    r.pick(&[Op::Addi, Op::Xori, Op::Andi, Op::Slti]),
                    d,
                    a,
                    0,
                    imm,
                ));
            }
            9..=11 => {
                let (op, w) = r.pick(&LOADS);
                code.push(i(op, d, 8, 0, r.below(512 / w as u32) as i32 * w));
            }
            12..=13 => {
                let (op, w) = r.pick(&STORES);
                code.push(i(op, 0, 8, b, r.below(512 / w as u32) as i32 * w));
            }
            14 => {
                // Dirección calculada a partir de un dato: carga dependiente.
                code.push(i(Op::Andi, d, a, 0, 0x1FC));
                code.push(i(Op::Add, d, d, 8, 0));
                code.push(i(Op::Lw, d, d, 0, 0));
                code.push(i(Op::Add, a, d, b, 0));
            }
            15..=16 => {
                let skip = 1 + r.below(4) as i32;
                code.push(i(r.pick(&BRANCH), 0, a, b, 4 * (skip + 1)));
            }
            17 => {
                let skip = 1 + r.below(3) as i32;
                code.push(i(Op::Jal, d, 0, 0, 4 * (skip + 1)));
            }
            18 => match r.below(3) {
                0 => code.push(Instr::csr(Op::Csrrs, d, 0xC02, 0, 0)),
                1 => code.push(Instr::csr(Op::Csrrw, d, 0x340, a, 0)),
                _ => code.push(Instr::csr(Op::Csrrc, d, 0x340, b, 0)),
            },
            _ => {
                code.push(i(Op::Addi, 17, 0, 0, r.pick(&[1, 11, 34, 36, 9])));
                code.push(i(Op::Ecall, 0, 0, 0, 0));
            }
        }
    }
    // Relleno para que ningún salto hacia delante pase del decremento del contador.
    code.extend([i(Op::Addi, 0, 0, 0, 0); 5]);
    code.push(i(Op::Addi, 9, 9, 0, -1));
    let back = (top as i32 - code.len() as i32) * 4;
    code.push(i(Op::Bne, 0, 9, 0, back));
    code.iter().map(Instr::encode).collect()
}

#[test]
fn golden_random_programs() {
    let mut r = Rng(0x0BAD_5EED);
    for n in 0..400 {
        let p = Program::from_words(TEXT_BASE, &random_program(&mut r));
        let mut configs = required_configs();
        configs.extend(l2_configs());
        configs.extend((0..6).map(|_| ("aleatoria", random_config(&mut r))));
        assert_same(&format!("aleatorio {n}"), &p, &configs);
    }
}

/// Instala un manejador que atiende teclas y ecalls sin tocar los registros del programa, y
/// anota en `s6` dónde llegó cada trap: un `mepc` impreciso cambia el resultado.
const INTERRUPTIBLE: &str = "
        la   s2, manejador
        csrw mtvec, s2
        li   s2, 0x880
        csrw mie, s2
        csrsi mstatus, 8
        j    programa
manejador:
        csrr s2, mcause
        csrr s7, mepc
        slli s3, s6, 5
        sub  s6, s3, s6
        add  s6, s6, s7
        add  s6, s6, s2
        bltz s2, tecla
        addi s7, s7, 4
        csrw mepc, s7
        mret
tecla:  li   s3, 0x40010000
        lw   s4, 4(s3)
        add  s5, s5, s4
        mret
programa:";

/// Interrumpe el pipeline en ciclos al azar y repite en monociclo las mismas interrupciones en la
/// misma posición del programa: el estado final debe coincidir bit a bit.
#[test]
fn golden_interrupts_are_precise() {
    let mut r = Rng(0x1BAD_B002);
    let prologue: Vec<u32> = asm(INTERRUPTIBLE).listing.iter().map(|l| l.raw).collect();
    let mut total = 0;
    for n in 0..250 {
        let mut words = prologue.clone();
        words.extend(random_program(&mut r));
        let p = Program::from_words(TEXT_BASE, &words);
        let mut cfg = random_config(&mut r);
        cfg.mode = Mode::Pipeline;

        // `(instrucciones retiradas al aceptarla, tecla)`.
        let mut taken = Vec::new();
        let mut s = Simulator::new(p.clone(), cfg.clone()).unwrap();
        let mut traps = 0;
        let gap = 1 + r.below(120);
        while s.halt().is_none() {
            assert!(s.arch().cycle < LIMIT);
            // Con tope: si siempre hubiera una pendiente al volver, el programa no avanzaría.
            if taken.len() < 60 && r.below(gap) == 0 && s.arch().sys.soc.pending_interrupts() == 0 {
                let key = 1 + r.below(255) as u8;
                s.with_soc(|soc| soc.push_key(key));
                taken.push((u64::MAX, key));
            }
            s.step(1);
            let c = &s.arch().csrs;
            if c.traps_taken > traps {
                traps = c.traps_taken;
                if c.mcause >> 31 == 1 {
                    taken.last_mut().unwrap().0 = s.arch().instret;
                }
            }
        }
        let m = s.metrics();
        let killed = !matches!(s.halt(), Some(Halt::Exit { .. })) as u64;
        assert_eq!(
            m.cycles,
            m.instructions_retired + m.cpi_stack.total() + killed,
            "{m:?}"
        );

        let single = SimConfig {
            mode: Mode::Single,
            ..Default::default()
        };
        let mut o = Simulator::new(p, single).unwrap();
        let mut pending = taken.iter().peekable();
        while o.halt().is_none() {
            if let Some((_, key)) = pending.next_if(|(at, _)| *at == o.arch().instret + 1) {
                o.with_soc(|soc| soc.push_key(*key));
            }
            o.step(1);
        }
        s.flush_caches();
        let (a, b) = (s.arch(), o.arch());
        let ctx = format!("{n}: {cfg:?} {taken:?}");
        assert_eq!(a.halt, b.halt, "{ctx}");
        assert_eq!((a.instret, traps), (b.instret, b.csrs.traps_taken), "{ctx}");
        assert_eq!(a.regs, b.regs, "{ctx}");
        assert_eq!(a.mscratch, b.mscratch, "{ctx}");
        assert!(
            a.sys.ram.nonzero_pages() == b.sys.ram.nonzero_pages(),
            "{ctx}"
        );
        total += taken.iter().filter(|t| t.0 != u64::MAX).count();
    }
    assert!(total > 3000, "solo {total} interrupciones");
}

/// Temporizador CLINT y escrituras MMIO: aunque cada motor recibe las interrupciones en momentos
/// distintos, el programa termina en el mismo estado.
#[test]
fn golden_timer_and_mmio() {
    let p = asm("
        .eqv FB, 0x40000000
        la   t0, manejador
        csrw mtvec, t0
        li   s0, 0x02004000       # mtimecmp
        li   s1, 0x0200BFF8       # mtime
        li   s2, 0x40030000       # GPIO
        li   s3, FB
        lw   t0, 0(s1)
        addi t0, t0, 200
        sw   t0, 0(s0)
        sw   zero, 4(s0)
        li   t0, 0x80
        csrw mie, t0
        csrsi mstatus, 8
        li   s5, 0                # suma del programa principal
        li   s6, 3000
b:      add  s5, s5, s6
        sw   s5, 1024(s3)         # escritura MMIO interrumpible
        addi s6, s6, -1
        bnez s6, b
espera: csrci mstatus, 8          # sin carrera entre la comprobación y wfi
        li   t0, 12
        bge  s4, t0, ya
        wfi
        csrsi mstatus, 8
        j    espera
ya:
        li   t0, 0
        j    fin
manejador:
        csrw mscratch, t0
        addi sp, sp, -4
        sw   t1, 0(sp)
        addi s4, s4, 1
        li   t0, 12
        bgt  s4, t0, basta        # cuenta y dibuja solo las 12 primeras
        sw   s4, 0(s2)            # LEDs
        slli t0, s4, 2
        add  t0, t0, s3
        sw   s4, 0(t0)            # un píxel por interrupción
        lw   t0, 0(s1)
        addi t0, t0, 700
        sw   t0, 0(s0)
        j    sal
basta:  addi s4, s4, -1
        li   t0, -1
        sw   t0, 4(s0)
sal:    lw   t1, 0(sp)
        addi sp, sp, 4
        csrr t0, mscratch
        mret
fin:    sw   zero, -4(sp)
        csrw mscratch, zero
    ");
    let mut configs = required_configs();
    configs.extend(l2_configs());
    let mut r = Rng(77);
    configs.extend((0..20).map(|_| ("aleatoria", random_config(&mut r))));
    let mut reference: Option<Simulator> = None;
    for (label, cfg) in configs {
        let mut s = Simulator::new(p.clone(), cfg.clone()).unwrap();
        assert_eq!(s.run(LIMIT), StopReason::Halted, "{label}");
        s.flush_caches();
        assert!(s.metrics().traps_taken >= 12);
        assert_eq!(s.arch().sys.soc.leds(), 12);
        let Some(r) = &reference else {
            reference = Some(s);
            continue;
        };
        let (a, b) = (s.arch(), r.arch());
        let ctx = format!("{label}: {cfg:?}");
        assert_eq!((a.halt, a.regs), (b.halt, b.regs), "{ctx}");
        let (d, e) = (&a.sys.soc, &b.sys.soc);
        assert_eq!(d.live_pixels(), e.live_pixels(), "{ctx}");
        assert_eq!((d.leds(), d.seven_seg()), (e.leds(), e.seven_seg()));
        assert!(a.sys.ram.nonzero_pages() == b.sys.ram.nonzero_pages());
    }
}

#[test]
fn forwarding_reduces_cycles_in_example_02() {
    let p = asm(examples::find("02_hazards_forwarding").unwrap().source);
    let cycles = |fwd| {
        run(&p, &pipeline(fwd, PredictorKind::AlwaysNotTaken))
            .1
            .metrics()
    };
    let (on, off) = (cycles(true), cycles(false));
    assert!(on.cycles < off.cycles, "{} vs {}", on.cycles, off.cycles);
    assert_eq!(on.instructions_retired, off.instructions_retired);
    // Con forwarding solo quedan los load-use, uno por vuelta.
    assert_eq!((on.load_use_stalls, on.data_stalls), (50, 50));
    assert!(on.forwarding_events > 0 && off.forwarding_events == 0);
}

#[test]
fn row_traversal_beats_column_traversal_in_example_04() {
    let src = examples::find("04_cache_row_vs_col").unwrap().source;
    let hit_rate = |order: &str| {
        let variant = src.replace(".equ RECORRIDO, 0", &format!(".equ RECORRIDO, {order}"));
        assert_ne!(variant, src);
        let cfg = SimConfig {
            l1d: CacheConfig {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let (_, s) = run(&asm(&variant), &cfg);
        s.arch().sys.l1d().unwrap().stats().hit_rate().unwrap()
    };
    let (rows, cols) = (hit_rate("1"), hit_rate("2"));
    // Líneas de 16 bytes: por filas falla uno de cada cuatro accesos; por columnas, todos.
    assert_eq!(rows, 0.75);
    assert_eq!(cols, 0.0);
}

#[test]
fn better_predictors_help_in_example_03() {
    let p = asm(examples::find("03_branch_prediction").unwrap().source);
    let m = |k| run(&p, &pipeline(true, k)).1.metrics();
    use PredictorKind::*;
    let (nt, one, two, btb) = (
        m(AlwaysNotTaken),
        m(OneBit),
        m(TwoBitSaturating),
        m(BtbTwoBit),
    );
    assert!(two.branch_mispredictions < one.branch_mispredictions);
    assert!(one.branch_mispredictions < nt.branch_mispredictions);
    assert_eq!(btb.branch_total, nt.branch_total);
    assert!(btb.cycles < two.cycles && two.cycles < nt.cycles);
}
