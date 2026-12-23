//! Un test (o más) por instrucción, ejecutando código máquina real en el motor monociclo.

use rv32_core::config::SimConfig;
use rv32_core::isa::{Instr, Op};
use rv32_core::machine::{Halt, Trap};
use rv32_core::memory::{MemFault, DATA_BASE, TEXT_BASE};
use rv32_core::program::Program;
use rv32_core::single_cycle::SingleCycle;

const MIN: u32 = 0x8000_0000;
const MAX: u32 = 0x7FFF_FFFF;
const NEG1: u32 = u32::MAX;

fn machine(code: &[Instr]) -> SingleCycle {
    let words: Vec<u32> = code.iter().map(Instr::encode).collect();
    let program = Program::from_words(TEXT_BASE, &words);
    let mut m = SingleCycle::new(&program, &SimConfig::default());
    m.arch.regs = [0; 32]; // sin los valores iniciales de sp y gp
    m
}

fn run(code: &[Instr], setup: &[(usize, u32)]) -> SingleCycle {
    let mut m = machine(code);
    for &(r, v) in setup {
        m.arch.regs[r] = v;
    }
    for _ in 0..1000 {
        m.tick();
    }
    assert!(m.arch.halt.is_some(), "el programa de prueba no termina");
    assert_eq!(m.arch.regs[0], 0, "x0 debe ser 0");
    m
}

fn ok(code: &[Instr], setup: &[(usize, u32)]) -> SingleCycle {
    let m = run(code, setup);
    assert_eq!(m.arch.halt, Some(Halt::EndOfText));
    m
}

/// `op x3, x1, x2`
fn rr(op: Op, a: u32, b: u32) -> u32 {
    ok(&[Instr::new(op, 3, 1, 2, 0)], &[(1, a), (2, b)])
        .arch
        .regs[3]
}
/// `op x3, x1, imm`
fn ri(op: Op, a: u32, imm: i32) -> u32 {
    ok(&[Instr::new(op, 3, 1, 0, imm)], &[(1, a)]).arch.regs[3]
}
/// ¿Toma el salto `op x1, x2, +8`?
fn br(op: Op, a: u32, b: u32) -> bool {
    let code = [
        Instr::new(op, 0, 1, 2, 8),
        Instr::new(Op::Addi, 3, 0, 0, 1),
        Instr::new(Op::Addi, 4, 0, 0, 1),
    ];
    let m = ok(&code, &[(1, a), (2, b)]);
    assert_eq!(m.arch.regs[4], 1);
    m.arch.regs[3] == 0
}
/// Carga desde una palabra 0x80FF_7F01 situada en `.data`.
fn load(op: Op, off: i32) -> u32 {
    let code = [Instr::new(Op::Sw, 0, 1, 2, 0), Instr::new(op, 3, 1, 0, off)];
    ok(&code, &[(1, DATA_BASE), (2, 0x80FF_7F01)]).arch.regs[3]
}
/// Escribe 0x1234_5678 con `op` sobre una palabra a unos y devuelve el resultado.
fn store(op: Op, off: i32) -> u32 {
    let code = [Instr::new(Op::Sw, 0, 1, 2, 0), Instr::new(op, 0, 1, 3, off)];
    ok(&code, &[(1, DATA_BASE), (2, NEG1), (3, 0x1234_5678)])
        .arch
        .sys
        .peek(DATA_BASE, 4)
}

// ---------- RV32I: U y saltos ----------

#[test]
fn lui() {
    let m = ok(&[Instr::new(Op::Lui, 3, 0, 0, 0xFFFF_F000u32 as i32)], &[]);
    assert_eq!(m.arch.regs[3], 0xFFFF_F000);
}
#[test]
fn auipc() {
    let nop = Instr::new(Op::Addi, 0, 0, 0, 0);
    let m = ok(&[nop, Instr::new(Op::Auipc, 3, 0, 0, 0x1000)], &[]);
    assert_eq!(m.arch.regs[3], TEXT_BASE + 4 + 0x1000);
    let m = ok(&[Instr::new(Op::Auipc, 3, 0, 0, -4096)], &[]);
    assert_eq!(m.arch.regs[3], TEXT_BASE - 4096);
}
#[test]
fn jal() {
    let code = [
        Instr::new(Op::Jal, 1, 0, 0, 12),
        Instr::new(Op::Addi, 3, 0, 0, 1),
        Instr::new(Op::Jal, 0, 0, 0, 8),
        Instr::new(Op::Jal, 0, 0, 0, -4), // salto hacia atrás
    ];
    let m = ok(&code, &[]);
    assert_eq!(m.arch.regs[1], TEXT_BASE + 4);
    assert_eq!(m.arch.regs[3], 0);
}
#[test]
fn jalr_clears_bit_zero() {
    let code = [
        Instr::new(Op::Jalr, 1, 5, 0, 1),
        Instr::new(Op::Addi, 3, 0, 0, 1),
    ];
    // destino = (TEXT+8 + 1) & !1 = TEXT+8
    let m = ok(&code, &[(5, TEXT_BASE + 8)]);
    assert_eq!((m.arch.regs[1], m.arch.regs[3]), (TEXT_BASE + 4, 0));
}
#[test]
fn jalr_same_source_and_destination() {
    let m = ok(&[Instr::new(Op::Jalr, 1, 1, 0, 4)], &[(1, TEXT_BASE)]);
    assert_eq!(m.arch.regs[1], TEXT_BASE + 4);
}
#[test]
fn jump_to_misaligned_target_traps_on_the_jump() {
    let m = run(&[Instr::new(Op::Jalr, 1, 5, 0, 2)], &[(5, TEXT_BASE)]);
    let target = TEXT_BASE + 2;
    let trap = Trap::MisalignedTarget { target };
    assert_eq!(
        m.arch.halt,
        Some(Halt::Trap {
            pc: TEXT_BASE,
            trap
        })
    );
    assert_eq!((m.arch.regs[1], m.arch.instret), (0, 0));
}
#[test]
fn not_taken_branch_with_misaligned_target_is_fine() {
    ok(&[Instr::new(Op::Bne, 0, 0, 0, 2)], &[]);
}
#[test]
fn beq() {
    assert!(br(Op::Beq, 5, 5));
    assert!(!br(Op::Beq, 5, 6));
}
#[test]
fn bne() {
    assert!(br(Op::Bne, 5, 6));
    assert!(!br(Op::Bne, NEG1, NEG1));
}
#[test]
fn blt() {
    assert!(br(Op::Blt, NEG1, 0));
    assert!(br(Op::Blt, MIN, MAX));
    assert!(!br(Op::Blt, 3, 3));
}
#[test]
fn bge() {
    assert!(br(Op::Bge, 3, 3));
    assert!(br(Op::Bge, 0, NEG1));
    assert!(!br(Op::Bge, MIN, MAX));
}
#[test]
fn bltu() {
    assert!(br(Op::Bltu, 0, NEG1));
    assert!(!br(Op::Bltu, NEG1, 0));
}
#[test]
fn bgeu() {
    assert!(br(Op::Bgeu, NEG1, 0));
    assert!(br(Op::Bgeu, 7, 7));
    assert!(!br(Op::Bgeu, MAX, MIN));
}

// ---------- RV32I: memoria ----------

#[test]
fn lb() {
    let expected = [0x01, 0x7F, NEG1, 0xFFFF_FF80];
    for (i, e) in expected.iter().enumerate() {
        assert_eq!(load(Op::Lb, i as i32), *e);
    }
}
#[test]
fn lbu() {
    for (i, e) in [0x01, 0x7F, 0xFF, 0x80].iter().enumerate() {
        assert_eq!(load(Op::Lbu, i as i32), *e);
    }
}
#[test]
fn lh() {
    assert_eq!(load(Op::Lh, 0), 0x7F01);
    assert_eq!(load(Op::Lh, 2), 0xFFFF_80FF);
}
#[test]
fn lhu() {
    assert_eq!(load(Op::Lhu, 0), 0x7F01);
    assert_eq!(load(Op::Lhu, 2), 0x80FF);
}
#[test]
fn lw() {
    assert_eq!(load(Op::Lw, 0), 0x80FF_7F01);
    // Desplazamiento negativo
    let code = [
        Instr::new(Op::Sw, 0, 1, 2, 0),
        Instr::new(Op::Lw, 3, 4, 0, -2048),
    ];
    let m = ok(&code, &[(1, DATA_BASE), (2, 77), (4, DATA_BASE + 2048)]);
    assert_eq!(m.arch.regs[3], 77);
}
#[test]
fn sb() {
    let e = [0xFFFF_FF78, 0xFFFF_78FF, 0xFF78_FFFF, 0x78FF_FFFF];
    for (i, e) in e.iter().enumerate() {
        assert_eq!(store(Op::Sb, i as i32), *e);
    }
}
#[test]
fn sh() {
    assert_eq!(store(Op::Sh, 0), 0xFFFF_5678);
    assert_eq!(store(Op::Sh, 2), 0x5678_FFFF);
}
#[test]
fn sw() {
    assert_eq!(store(Op::Sw, 0), 0x1234_5678);
}
#[test]
fn misaligned_access_policy() {
    let code = [Instr::new(Op::Lw, 3, 1, 0, 1)];
    let m = run(&code, &[(1, DATA_BASE)]);
    assert!(matches!(
        m.arch.halt,
        Some(Halt::Trap {
            trap: Trap::Memory(MemFault::Misaligned { .. }),
            ..
        })
    ));
    let words = [
        Instr::new(Op::Sw, 0, 1, 2, 1).encode(),
        Instr::new(Op::Lh, 3, 1, 0, 3).encode(),
    ];
    let cfg = SimConfig {
        allow_misaligned: true,
        ..Default::default()
    };
    let mut m = SingleCycle::new(&Program::from_words(TEXT_BASE, &words), &cfg);
    m.arch.regs[1] = DATA_BASE;
    m.arch.regs[2] = 0x8765_4321;
    (0..3).for_each(|_| m.tick());
    assert_eq!(m.arch.regs[3], 0xFFFF_8765);
}
#[test]
fn store_to_text_and_wild_load_trap() {
    let m = run(&[Instr::new(Op::Sw, 0, 1, 0, 0)], &[(1, TEXT_BASE)]);
    assert!(matches!(
        m.arch.halt,
        Some(Halt::Trap {
            trap: Trap::Memory(MemFault::Protection { .. }),
            ..
        })
    ));
    let m = run(&[Instr::new(Op::Lw, 3, 0, 0, 0)], &[]);
    assert!(matches!(
        m.arch.halt,
        Some(Halt::Trap {
            trap: Trap::Memory(MemFault::Unmapped { .. }),
            ..
        })
    ));
}

// ---------- RV32I: ALU ----------

#[test]
fn addi() {
    assert_eq!(ri(Op::Addi, 5, -6), NEG1);
    assert_eq!(ri(Op::Addi, MAX, 1), MIN);
    assert_eq!(ri(Op::Addi, 0, -2048), 0xFFFF_F800);
}
#[test]
fn slti() {
    assert_eq!(ri(Op::Slti, NEG1, 0), 1);
    assert_eq!(ri(Op::Slti, 0, -1), 0);
    assert_eq!(ri(Op::Slti, 4, 4), 0);
}
#[test]
fn sltiu_sign_extends_then_compares_unsigned() {
    assert_eq!(ri(Op::Sltiu, 5, -1), 1);
    assert_eq!(ri(Op::Sltiu, NEG1, -1), 0);
    assert_eq!(ri(Op::Sltiu, 0, 1), 1); // seqz
}
#[test]
fn xori() {
    assert_eq!(ri(Op::Xori, 0x0F0F_0F0F, -1), 0xF0F0_F0F0);
}
#[test]
fn ori() {
    assert_eq!(ri(Op::Ori, 0x1000, 0x0FF), 0x10FF);
    assert_eq!(ri(Op::Ori, 0, -16), 0xFFFF_FFF0);
}
#[test]
fn andi() {
    assert_eq!(ri(Op::Andi, 0xFFFF_1234, 0x0F0), 0x30);
    assert_eq!(ri(Op::Andi, 0xFFFF_1234, -16), 0xFFFF_1230);
}
#[test]
fn slli() {
    assert_eq!(ri(Op::Slli, 1, 31), MIN);
    assert_eq!(ri(Op::Slli, NEG1, 0), NEG1);
}
#[test]
fn srli() {
    assert_eq!(ri(Op::Srli, MIN, 31), 1);
}
#[test]
fn srai() {
    assert_eq!(ri(Op::Srai, MIN, 31), NEG1);
    assert_eq!(ri(Op::Srai, MAX, 30), 1);
}
#[test]
fn add() {
    assert_eq!(rr(Op::Add, NEG1, 1), 0);
    assert_eq!(rr(Op::Add, MAX, MAX), 0xFFFF_FFFE);
}
#[test]
fn sub() {
    assert_eq!(rr(Op::Sub, 0, 1), NEG1);
    assert_eq!(rr(Op::Sub, MIN, 1), MAX);
}
#[test]
fn sll_uses_low_five_bits() {
    assert_eq!(rr(Op::Sll, 1, 33), 2);
    assert_eq!(rr(Op::Sll, 1, 0xFFFF_FFE0), 1);
}
#[test]
fn slt() {
    assert_eq!(rr(Op::Slt, MIN, MAX), 1);
    assert_eq!(rr(Op::Slt, MAX, MIN), 0);
}
#[test]
fn sltu() {
    assert_eq!(rr(Op::Sltu, MIN, MAX), 0);
    assert_eq!(rr(Op::Sltu, 0, NEG1), 1); // snez
}
#[test]
fn xor() {
    assert_eq!(rr(Op::Xor, 0xAAAA_AAAA, NEG1), 0x5555_5555);
}
#[test]
fn srl_uses_low_five_bits() {
    assert_eq!(rr(Op::Srl, MIN, 32 + 4), 0x0800_0000);
}
#[test]
fn sra_uses_low_five_bits() {
    assert_eq!(rr(Op::Sra, MIN, 32 + 4), 0xF800_0000);
}
#[test]
fn or() {
    assert_eq!(rr(Op::Or, 0xF0, 0x0F), 0xFF);
}
#[test]
fn and() {
    assert_eq!(rr(Op::And, 0xFF, 0x3C), 0x3C);
}
#[test]
fn fence_is_a_retired_noop() {
    let m = ok(&[Instr::new(Op::Fence, 0, 0, 0, 0xFF)], &[]);
    assert_eq!(m.arch.instret, 1);
}
#[test]
fn x0_ignores_writes() {
    let code = [
        Instr::new(Op::Addi, 0, 0, 0, 99),
        Instr::new(Op::Addi, 3, 0, 0, 1),
    ];
    assert_eq!(ok(&code, &[]).arch.regs[3], 1);
}

// ---------- RV32I: sistema ----------

#[test]
fn ecall_exit_retires_and_reports_code() {
    let m = run(&[Instr::new(Op::Ecall, 0, 0, 0, 0)], &[(17, 93), (10, 42)]);
    assert_eq!(m.arch.halt, Some(Halt::Exit { code: 42 }));
    assert_eq!(m.arch.instret, 1);
}
#[test]
fn ecall_print_services() {
    let cases: [(u32, u32, &str); 5] = [
        (1, NEG1, "-1"),
        (11, 'Z' as u32, "Z"),
        (34, 0xBEEF, "0x0000beef"),
        (35, 5, "0b00000000000000000000000000000101"),
        (36, NEG1, "4294967295"),
    ];
    for (a7, a0, text) in cases {
        let m = ok(&[Instr::new(Op::Ecall, 0, 0, 0, 0)], &[(17, a7), (10, a0)]);
        assert_eq!(m.arch.console.text(), text);
        assert_eq!(m.arch.regs[10], a0);
    }
}
#[test]
fn ecall_print_string_and_sbrk() {
    let code = [
        Instr::new(Op::Sw, 0, 1, 2, 0),
        Instr::new(Op::Ecall, 0, 0, 0, 0),
        Instr::new(Op::Addi, 17, 0, 0, 9),
        Instr::new(Op::Addi, 10, 0, 0, 16),
        Instr::new(Op::Ecall, 0, 0, 0, 0),
        Instr::new(Op::Addi, 5, 10, 0, 0),
        Instr::new(Op::Addi, 10, 0, 0, 0),
        Instr::new(Op::Ecall, 0, 0, 0, 0),
    ];
    let hola = u32::from_le_bytes(*b"ok!\0");
    let m = ok(
        &code,
        &[(1, DATA_BASE), (2, hola), (10, DATA_BASE), (17, 4)],
    );
    assert_eq!(m.arch.console.text(), "ok!");
    assert_eq!(m.arch.regs[10], m.arch.regs[5] + 16);
}
#[test]
fn unknown_ecall_traps() {
    let m = run(&[Instr::new(Op::Ecall, 0, 0, 0, 0)], &[(17, 1234)]);
    assert!(matches!(
        m.arch.halt,
        Some(Halt::Trap {
            trap: Trap::UnknownEcall { code: 1234 },
            ..
        })
    ));
    assert_eq!(m.arch.instret, 0);
}
#[test]
fn ebreak_pauses_but_does_not_halt() {
    let mut m = machine(&[
        Instr::new(Op::Ebreak, 0, 0, 0, 0),
        Instr::new(Op::Addi, 3, 0, 0, 1),
    ]);
    m.tick();
    assert!(m.arch.ebreak && m.arch.halt.is_none());
    m.tick();
    assert!(!m.arch.ebreak);
    assert_eq!(m.arch.regs[3], 1);
}
#[test]
fn illegal_instruction_traps_with_pc() {
    let mut m = SingleCycle::new(&Program::from_words(TEXT_BASE, &[0]), &SimConfig::default());
    m.tick();
    assert_eq!(
        m.arch.halt,
        Some(Halt::Trap {
            pc: TEXT_BASE,
            trap: Trap::IllegalInstruction { raw: 0 }
        })
    );
}

// ---------- RV32M ----------

#[test]
fn mul() {
    assert_eq!(rr(Op::Mul, NEG1, NEG1), 1);
    assert_eq!(rr(Op::Mul, 0x1_0001, 0x1_0001), 0x2_0001);
}
#[test]
fn mulh() {
    assert_eq!(rr(Op::Mulh, NEG1, NEG1), 0);
    assert_eq!(rr(Op::Mulh, MIN, MIN), 0x4000_0000);
    assert_eq!(rr(Op::Mulh, MIN, MAX), 0xC000_0000);
}
#[test]
fn mulhsu() {
    assert_eq!(rr(Op::Mulhsu, NEG1, NEG1), NEG1);
    assert_eq!(rr(Op::Mulhsu, MIN, NEG1), MIN);
    assert_eq!(rr(Op::Mulhsu, 1, NEG1), 0);
}
#[test]
fn mulhu() {
    assert_eq!(rr(Op::Mulhu, NEG1, NEG1), 0xFFFF_FFFE);
    assert_eq!(rr(Op::Mulhu, MIN, 2), 1);
}
#[test]
fn div() {
    assert_eq!(rr(Op::Div, (-7i32) as u32, 2), (-3i32) as u32);
    assert_eq!(rr(Op::Div, 7, 0), NEG1);
    assert_eq!(rr(Op::Div, MIN, NEG1), MIN);
}
#[test]
fn divu() {
    assert_eq!(rr(Op::Divu, (-7i32) as u32, 2), 0x7FFF_FFFC);
    assert_eq!(rr(Op::Divu, 7, 0), NEG1);
    assert_eq!(rr(Op::Divu, MIN, NEG1), 0);
}
#[test]
fn rem() {
    assert_eq!(rr(Op::Rem, (-7i32) as u32, 2), NEG1);
    assert_eq!(rr(Op::Rem, 7, (-2i32) as u32), 1);
    assert_eq!(rr(Op::Rem, MIN, 0), MIN);
    assert_eq!(rr(Op::Rem, MIN, NEG1), 0);
}
#[test]
fn remu() {
    assert_eq!(rr(Op::Remu, NEG1, 10), 5);
    assert_eq!(rr(Op::Remu, 7, 0), 7);
    assert_eq!(rr(Op::Remu, MIN, NEG1), MIN);
}

// ---------- Zicsr ----------

const MSCRATCH: u16 = 0x340;

fn csr_op(op: Op, rs1: u8, uimm: i32) -> (u32, u32) {
    let code = [
        Instr::csr(Op::Csrrw, 0, MSCRATCH, 1, 0),
        Instr::csr(op, 3, MSCRATCH, rs1, uimm),
    ];
    let m = ok(&code, &[(1, 0b1100), (2, 0b1010)]);
    (m.arch.regs[3], m.arch.mscratch)
}
#[test]
fn csrrw() {
    assert_eq!(csr_op(Op::Csrrw, 2, 0), (0b1100, 0b1010));
}
#[test]
fn csrrs() {
    assert_eq!(csr_op(Op::Csrrs, 2, 0), (0b1100, 0b1110));
}
#[test]
fn csrrc() {
    assert_eq!(csr_op(Op::Csrrc, 2, 0), (0b1100, 0b0100));
}
#[test]
fn csrrwi() {
    assert_eq!(csr_op(Op::Csrrwi, 0, 31), (0b1100, 31));
    assert_eq!(csr_op(Op::Csrrwi, 0, 0), (0b1100, 0));
}
#[test]
fn csrrsi() {
    assert_eq!(csr_op(Op::Csrrsi, 0, 1), (0b1100, 0b1101));
    assert_eq!(csr_op(Op::Csrrsi, 0, 0), (0b1100, 0b1100));
}
#[test]
fn csrrci() {
    assert_eq!(csr_op(Op::Csrrci, 0, 4), (0b1100, 0b1000));
}
#[test]
fn counters_are_readable_and_read_only() {
    let nop = Instr::new(Op::Addi, 0, 0, 0, 0);
    let read = |rd, csr| Instr::csr(Op::Csrrs, rd, csr, 0, 0);
    let m = ok(
        &[
            nop,
            nop,
            read(3, 0xC00),
            read(4, 0xC02),
            read(5, 0xC80),
            read(6, 0xC82),
        ],
        &[(5, 9), (6, 9)],
    );
    assert_eq!(m.arch.regs[3..7], [2, 3, 0, 0]);

    for bad in [
        Instr::csr(Op::Csrrw, 0, 0xC00, 0, 0),
        Instr::csr(Op::Csrrs, 3, 0xC02, 1, 0),
        Instr::csr(Op::Csrrsi, 3, 0xC82, 0, 1),
        Instr::csr(Op::Csrrs, 3, 0x7C0, 0, 0),
    ] {
        let m = run(&[bad], &[]);
        assert!(
            matches!(
                m.arch.halt,
                Some(Halt::Trap {
                    trap: Trap::IllegalCsr { .. },
                    ..
                })
            ),
            "{bad:?}"
        );
    }
}
