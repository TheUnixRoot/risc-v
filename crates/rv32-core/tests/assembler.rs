//! Ensamblador: sintaxis, directivas, pseudoinstrucciones y diagnósticos.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::{asm, run_single, words};
use rv32_core::assembler::assemble;
use rv32_core::disasm::disassemble;
use rv32_core::machine::Halt;
use rv32_core::memory::{DATA_BASE, TEXT_BASE};

fn dis(src: &str) -> Vec<String> {
    words(src).into_iter().map(disassemble).collect()
}

/// Primer error de un fuente incorrecto: (línea, columna, mensaje).
fn error(src: &str) -> (u32, u32, String) {
    let e = assemble(src).expect_err("debería fallar").remove(0);
    (e.line, e.column, e.message)
}

fn data(src: &str, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    asm(src).build_memory(false).read_bytes(DATA_BASE, &mut out);
    out
}

#[test]
fn pseudo_instructions_expand_to_the_standard_sequences() {
    let cases: &[(&str, &[&str])] = &[
        ("nop", &["addi zero, zero, 0"]),
        ("mv a0, a1", &["addi a0, a1, 0"]),
        ("not a0, a1", &["xori a0, a1, -1"]),
        ("neg a0, a1", &["sub a0, zero, a1"]),
        ("seqz a0, a1", &["sltiu a0, a1, 1"]),
        ("snez a0, a1", &["sltu a0, zero, a1"]),
        ("sltz a0, a1", &["slt a0, a1, zero"]),
        ("sgtz a0, a1", &["slt a0, zero, a1"]),
        ("beqz a0, 8", &["beq a0, zero, 8"]),
        ("bnez a0, 8", &["bne a0, zero, 8"]),
        ("blez a0, 8", &["bge zero, a0, 8"]),
        ("bgez a0, 8", &["bge a0, zero, 8"]),
        ("bltz a0, 8", &["blt a0, zero, 8"]),
        ("bgtz a0, 8", &["blt zero, a0, 8"]),
        ("bgt a0, a1, 8", &["blt a1, a0, 8"]),
        ("ble a0, a1, 8", &["bge a1, a0, 8"]),
        ("bgtu a0, a1, 8", &["bltu a1, a0, 8"]),
        ("bleu a0, a1, 8", &["bgeu a1, a0, 8"]),
        ("j 8", &["jal zero, 8"]),
        ("jal 8", &["jal ra, 8"]),
        ("jr a0", &["jalr zero, 0(a0)"]),
        ("jalr a0", &["jalr ra, 0(a0)"]),
        ("jalr t0, a0, 4", &["jalr t0, 4(a0)"]),
        ("jalr t0, 4(a0)", &["jalr t0, 4(a0)"]),
        ("ret", &["jalr zero, 0(ra)"]),
        ("f: call f", &["auipc ra, 0x0", "jalr ra, 0(ra)"]),
        (
            "f: nop\ntail f",
            &["addi zero, zero, 0", "auipc t1, 0x0", "jalr zero, -4(t1)"],
        ),
        ("rdcycle a0", &["csrrs a0, cycle, zero"]),
        ("rdinstreth a0", &["csrrs a0, instreth, zero"]),
        ("csrr a0, 0xC00", &["csrrs a0, cycle, zero"]),
        ("csrw mscratch, a0", &["csrrw zero, mscratch, a0"]),
        ("csrsi mscratch, 5", &["csrrsi zero, mscratch, 5"]),
        ("fence", &["fence iorw, iorw"]),
        ("fence rw, w", &["fence rw, w"]),
    ];
    for (src, expected) in cases {
        assert_eq!(dis(src), *expected, "{src}");
    }
}

#[test]
fn li_covers_the_whole_32_bit_range() {
    let one = |v: &str| words(&format!("li a0, {v}")).len();
    assert_eq!((one("0"), one("2047"), one("-2048")), (1, 1, 1));
    assert_eq!((one("0x12345000"), one("0xFFFFFFFF")), (1, 1));
    assert_eq!((one("2048"), one("-2049")), (2, 2));
    for v in [
        0u32,
        1,
        2047,
        2048,
        0x7FF,
        0x800,
        0xFFF,
        0x1000,
        0x1800,
        0x7FFF_F7FF,
        0x7FFF_F800,
        0x7FFF_FFFF,
        0x8000_0000,
        0x8000_0800,
        0xFFFF_F7FF,
        0xFFFF_F800,
        0xFFFF_FFFF,
        0xDEAD_BEEF,
    ] {
        assert_eq!(run_single(&asm(&format!("li a0, {v}"))).arch.regs[10], v);
        let signed = v as i32;
        assert_eq!(
            run_single(&asm(&format!("li a0, {signed}"))).arch.regs[10],
            v
        );
    }
}

#[test]
fn li_with_forward_constants_and_addresses() {
    let m = run_single(&asm(
        "li a0, K\nli a1, buf\nli a2, 7\n.equ K, 5\n.data\nbuf: .word 0",
    ));
    assert_eq!(m.arch.regs[10..13], [5, DATA_BASE, 7]);
}

#[test]
fn la_reaches_data_and_code() {
    let m = run_single(&asm(
        "aqui: la a0, x+4\nla a1, aqui\nlw a2, x\nli a3, 9\nsw a3, x, t0\nlw a4, x\n.data\n.word 1\nx: .word 42, 43",
    ));
    assert_eq!(m.arch.regs[10..15], [DATA_BASE + 8, TEXT_BASE, 42, 9, 9]);
}

#[test]
fn number_formats_and_expressions() {
    let v = |e: &str| run_single(&asm(&format!("li a0, {e}"))).arch.regs[10] as i32;
    assert_eq!(v("0x1F"), 31);
    assert_eq!(v("0b1011"), 11);
    assert_eq!(v("017"), 15);
    assert_eq!(v("'A'"), 65);
    assert_eq!(v("'\\n'"), 10);
    assert_eq!(v("'\\''"), 39);
    assert_eq!(v("'#'"), 35);
    assert_eq!(v("2 + 3 * 4"), 14);
    assert_eq!(v("(2 + 3) * 4"), 20);
    assert_eq!(v("10 - 3 - 2"), 5);
    assert_eq!(v("1 << 4 | 1"), 17);
    assert_eq!(v("~0 & 0xFF"), 255);
    assert_eq!(v("-(5 % 3)"), -2);
}

#[test]
fn directives_lay_out_data() {
    let src = r#"
.data
a: .byte 1, -1, 0xFF
b: .half 0x1234        # se alinea a 2
c: .word 0xCAFEBABE, b, 1:2
d: .ascii "ab" , "c"
e: .asciz "ñ\t\x41\0"
   .align 3
f: .space 2, 7
   .balign 4
g: .word . - a
"#;
    let p = asm(src);
    let sym = |n: &str| p.symbols[n] - DATA_BASE;
    assert_eq!(
        ["a", "b", "c", "d", "e", "f", "g"].map(sym),
        [0, 4, 8, 24, 27, 40, 44]
    );
    let mut m = [0u8; 48];
    p.build_memory(false).read_bytes(DATA_BASE, &mut m);
    assert_eq!(m[0..6], [1, 255, 255, 0, 0x34, 0x12]);
    assert_eq!(m[8..12], [0xBE, 0xBA, 0xFE, 0xCA]);
    assert_eq!(m[12..16], (DATA_BASE + 4).to_le_bytes());
    assert_eq!(m[16..24], [1, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(&m[24..27], b"abc");
    assert_eq!(&m[27..33], b"\xC3\xB1\tA\0\0");
    assert_eq!(m[40..48], [7, 7, 0, 0, 44, 0, 0, 0]);
}

#[test]
fn sections_are_placed_in_order_and_can_be_interleaved() {
    let p = asm(".bss\nz: .space 8\n.rodata\nr: .word 3\n.data\nd: .word 1\n.section .rodata.str1.4,\"aMS\",@progbits,1\ns: .asciz \"x\"\n.data\ne: .word 2");
    let s = |n: &str| p.symbols[n];
    assert_eq!((s("d"), s("e")), (DATA_BASE, DATA_BASE + 4));
    assert_eq!(
        (s("r"), s("s"), s("z")),
        (DATA_BASE + 16, DATA_BASE + 20, DATA_BASE + 32)
    );
    assert_eq!(p.build_memory(false).read_u32(s("r")), 3);
}

#[test]
fn equ_supports_lengths_and_forward_references() {
    let src = ".data\nmsg: .ascii \"hola\"\n.equ LEN, . - msg\n.equ A, B + 1\n.equ B, LEN * 2\n.text\nli a0, LEN\nli a1, A";
    let m = run_single(&asm(src));
    assert_eq!(m.arch.regs[10..12], [4, 9]);
}

#[test]
fn numeric_local_labels() {
    let src = "li a0, 3\n1: addi a0, a0, -1\nbnez a0, 1b\nj 1f\nli a1, 1\n1: li a2, 2\nj 1f\n1:";
    let m = run_single(&asm(src));
    assert_eq!(m.arch.regs[10..13], [0, 0, 2]);
}

#[test]
fn syntax_flexibility() {
    // Comentarios, `;`, etiquetas múltiples, registros xN, coma opcional tras registro.
    let src = "a: b: ADDI x10 x0 5 # uno\n  add a1, a0, a0 // dos\nli a2, 1; li a3, 2\n.data\n s: .asciz \"# no // es comentario\"";
    let p = asm(src);
    assert_eq!(p.symbols["a"], p.symbols["b"]);
    let m = run_single(&p);
    assert_eq!(m.arch.regs[10..14], [5, 10, 1, 2]);
    assert_eq!(data(src, 4), b"# no");
}

#[test]
fn relocation_operators() {
    let src = "lui a0, %hi(v)\nlw a1, %lo(v)(a0)\naddi a0, a0, %lo(v)\n1: auipc a2, %pcrel_hi(v)\nlw a3, %pcrel_lo(1b)(a2)\n.data\n.space 0x900\nv: .word 77";
    let m = run_single(&asm(src));
    assert_eq!(
        (m.arch.regs[10], m.arch.regs[11], m.arch.regs[13]),
        (DATA_BASE + 0x900, 77, 77)
    );
}

#[test]
fn entry_point_rules() {
    assert_eq!(asm("nop\nmain: nop").entry, TEXT_BASE);
    assert_eq!(asm(".globl main\nnop\nmain: nop").entry, TEXT_BASE + 4);
    assert_eq!(asm("nop\nnop\n_start: nop").entry, TEXT_BASE + 8);
    // `ret` desde main termina limpiamente.
    let m = run_single(&asm(".globl main\nf: nop\nmain: li a0, 1\nret\nnop"));
    assert_eq!(m.arch.halt, Some(Halt::EndOfText));
}

#[test]
fn source_map_links_pc_line_and_text() {
    let p = asm("# comentario\nini:\n    li a0, 0x12345678  # dos palabras\n    j ini");
    let l = &p.listing;
    assert_eq!(l.len(), 3);
    assert_eq!(l[0].label.as_deref(), Some("ini"));
    assert_eq!(
        (l[0].line, l[1].line, l[2].line),
        (Some(3), Some(3), Some(4))
    );
    assert_eq!(l[1].source.as_deref(), Some("li a0, 0x12345678"));
    assert_eq!(l[1].disasm, "addi a0, a0, 1656");
    assert_eq!(l[2].disasm, "jal zero, 0x00400000 <ini>");
}

#[test]
fn diagnostics_point_to_line_and_column() {
    let cases: &[(&str, u32, u32, &str)] = &[
        ("nop\n  foo a0, a1", 2, 3, "instrucción desconocida: foo"),
        ("addi a0, a1, 5000", 1, 14, "fuera de rango"),
        ("addi a0, a1", 1, 1, "se escribe «addi rd, rs1, imm»"),
        ("add a0, a1, 5", 1, 13, "se esperaba un registro"),
        ("add a0, a1, x32", 1, 13, "registro"),
        ("j nada", 1, 3, "símbolo no definido: nada"),
        ("a: nop\na: nop", 2, 1, "ya se definió en la línea 1"),
        ("slli a0, a0, 32", 1, 14, "fuera de rango"),
        ("lw a0, a1", 1, 8, "operando de memoria"),
        ("lw a0, 4096(a1)", 1, 8, "fuera de rango"),
        (".data\n.byte 256", 2, 7, "no cabe en 8 bits"),
        (".data\nadd a0, a0, a0", 2, 1, "deben ir en .text"),
        (".foo 1", 1, 1, "directiva desconocida"),
        (".asciz hola", 1, 8, "cadena entre comillas"),
        (".data\n.asciz \"abc", 2, 8, "cadena sin cerrar"),
        ("li a0, 0x1FFFFFFFF", 1, 8, "no cabe en 32 bits"),
        ("li a0, 12abc", 1, 8, "número no válido"),
        ("li a0, 1/0", 1, 9, "división por cero"),
        ("j 1f", 1, 3, "posterior"),
        ("j 1b", 1, 3, "anterior"),
        ("add a0, a1, a2,", 1, 16, "después de la coma"),
        ("ecall 5", 1, 7, "no admite operandos"),
        ("a0: nop", 1, 1, "es un registro"),
        ("csrr a0, foo", 1, 10, "CSR desconocida"),
        (".equ A, B\n.equ B, A", 1, 9, "símbolo no definido"),
        (".data\n.space 99999999", 2, 8, "fuera de rango"),
        ("nop @", 1, 5, "carácter inesperado"),
        (".align 40", 1, 8, "fuera de rango"),
        (".macro x", 1, 1, "no está soportada"),
    ];
    for (src, line, col, msg) in cases {
        let (l, c, m) = error(src);
        assert!(m.contains(msg), "{src:?}: {m}");
        assert_eq!((l, c), (*line, *col), "{src:?}: {m}");
    }
}

#[test]
fn all_errors_are_reported_together() {
    let errs = assemble("foo\nnop\nbar\naddi a0").expect_err("errores");
    assert_eq!(errs.iter().map(|e| e.line).collect::<Vec<_>>(), [1, 3]);
    assert_eq!(
        errs[0].to_string(),
        "Error en línea 1, columna 1: instrucción desconocida: foo"
    );
}

#[test]
fn branch_reach_is_checked() {
    let far = |n: usize| format!("beq a0, a0, fin\n.space {n}\nfin: nop");
    assert!(assemble(&far(4088)).is_ok());
    assert!(error(&far(4092)).2.contains("fuera del alcance"));
}

#[test]
fn hostile_input_is_rejected_without_crashing() {
    let deep = format!("li a0, {}1{}", "(".repeat(100_000), ")".repeat(100_000));
    let long = format!("li a0, 1{}", "+1".repeat(100_000));
    let minus = format!("li a0, {}1", "-".repeat(100_000));
    for src in [deep, long, minus] {
        assert!(error(&src).2.contains("demasiado compleja"));
    }
    for src in [
        ".data\n.word 1:4000000",
        ".data\n.word 0:1000000, 0:1000000",
        ".data\n.comm x, 4194304, 65536\n.space 4194304",
        ".text\n.space 4000000",
        ".equ x, 0x7FFFFFFF*0x7FFFFFFF*0x7FFFFFFF",
        "li a0, 1 << 99",
        "li a0, -1 << -1",
        "\u{0}\u{1}\u{feff}",
        ":::",
        "\"",
        "'",
        "%",
        "%hi",
        "%hi(",
        "lw a0, (",
        "lw a0, 1(",
        ".equ",
        ".equ x",
        "99999999999999999999:",
    ] {
        assert!(assemble(src).is_err(), "{src:?}");
    }
    assert!(assemble("").is_ok());
}

#[test]
fn accepts_compiler_output() {
    let src = r#"
	.attribute	4, 16
	.attribute	5, "rv32i2p1_m2p0"
	.file	"t.c"
	.option nopic
	.text
	.globl	doble                           # -- Begin function doble
	.p2align	2
	.type	doble,@function
doble:                                  # @doble
.Lfunc_begin0:
	.cfi_startproc
	slli	a0, a0, 1
	ret
.Lfunc_end0:
	.size	doble, .Lfunc_end0-doble
	.cfi_endproc
	.globl	main
main:
	addi	sp, sp, -16
	sw	ra, 12(sp)
	lui	a0, %hi(v)
	lw	a0, %lo(v)(a0)
	call	doble
	lw	ra, 12(sp)
	addi	sp, sp, 16
	ret
	.type	v,@object
	.section	.sdata,"aw",@progbits
	.p2align	2, 0x0
v:
	.word	21
	.size	v, 4
	.ident	"clang version 18"
	.section	".note.GNU-stack","",@progbits
	.addrsig
"#;
    assert_eq!(run_single(&asm(src)).arch.regs[10], 42);
}

/// Contrasta la codificación con LLVM si `llvm-mc` está instalado (si no, no hace nada).
#[test]
fn encodings_match_llvm() {
    use rv32_core::isa::{Format, Instr, Op};
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut seed = 0x1234_5678u32;
    let mut rnd = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    let mut expected = Vec::new();
    for &op in Op::ALL {
        for _ in 0..40 {
            let (rd, rs1, rs2) = (rnd(32) as u8, rnd(32) as u8, rnd(32) as u8);
            let imm12 = rnd(4096) as i32 - 2048;
            let i = match op.format() {
                Format::R => Instr::new(op, rd, rs1, rs2, 0),
                Format::I => Instr::new(op, rd, rs1, 0, imm12),
                Format::Shift => Instr::new(op, rd, rs1, 0, rnd(32) as i32),
                Format::S => Instr::new(op, 0, rs1, rs2, imm12),
                Format::B => Instr::new(op, 0, rs1, rs2, (rnd(2048) as i32 - 1024) * 4),
                Format::U => Instr::new(op, rd, 0, 0, (rnd(1 << 20) << 12) as i32),
                Format::J => Instr::new(op, rd, 0, 0, (rnd(1 << 19) as i32 - (1 << 18)) * 4),
                Format::Csr => Instr::csr(op, rd, 0xC00 + rnd(3) as u16, rs1, 0),
                Format::CsrImm => Instr::csr(op, rd, 0x340, 0, rnd(32) as i32),
                Format::Sys => Instr::new(op, 0, 0, 0, 0),
                Format::Fence => {
                    Instr::new(op, 0, 0, 0, ((1 + rnd(15)) << 4 | (1 + rnd(15))) as i32)
                }
            };
            expected.push(i.encode());
        }
    }
    let text: String = expected.iter().map(|w| disassemble(*w) + "\n").collect();
    // Ida y vuelta con el ensamblador propio.
    assert_eq!(words(&text), expected);

    let child = Command::new("llvm-mc")
        .args([
            "-triple=riscv32",
            "-mattr=+m",
            "--show-encoding",
            "--riscv-no-aliases",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        eprintln!("llvm-mc no disponible: se omite el contraste externo");
        return;
    };
    let mut stdin = child.stdin.take().expect("stdin");
    let writer = std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    let out = child.wait_with_output().expect("llvm-mc");
    writer.join().expect("hilo").expect("escritura");
    let llvm: Vec<u32> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let bytes = l.split("encoding: [").nth(1)?.split(']').next()?;
            let b: Vec<u8> = bytes
                .split(',')
                .map(|x| u8::from_str_radix(x.trim().trim_start_matches("0x"), 16).expect("hex"))
                .collect();
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        })
        .collect();
    assert_eq!(llvm.len(), expected.len());
    for (l, e) in llvm.iter().zip(&expected) {
        assert_eq!(l, e, "{}", disassemble(*e));
    }
}

/// Entradas pequeñas que describen resultados enormes: deben fallar o acabar enseguida.
#[test]
fn small_input_cannot_exhaust_the_machine() {
    let start = std::time::Instant::now();
    // Una reubicación que se refiere a sí misma.
    let (_, col, msg) = error("L1: auipc a0, %pcrel_hi(%pcrel_lo(L1))");
    assert_eq!(col, 25);
    assert!(msg.contains("otra reubicación"), "{msg}");
    // Una expresión larga repetida millones de veces.
    let sum = vec!["1"; 90].join("+");
    assert_eq!(data(&format!(".data\n.byte {sum} : 4194304"), 2), [90, 90]);
    // Un nombre larguísimo que cada instrucción del listado repetiría.
    let name = "x".repeat(500_000);
    let (.., msg) = error(&format!("{name}: 1: {}", "j 1b;".repeat(20_000)));
    assert!(msg.contains("255 caracteres"), "{msg}");
    // Cadenas de definiciones hacia delante, en el peor orden y en círculo.
    let mut chain: String = (0..20_000)
        .map(|i| format!(".equ k{i}, k{}\n", i + 1))
        .collect();
    chain.push_str(".equ k20000, 7\nli a0, k0");
    // La primera pasada reserva dos palabras: aún no conoce el valor.
    assert_eq!(dis(&chain), ["lui a0, 0x0", "addi a0, a0, 7"]);
    let (line, _, msg) = error(".equ a, b\n.equ b, a");
    assert_eq!((line, msg.contains("no definido")), (1, true), "{msg}");
    assert!(start.elapsed().as_secs() < 10);
}

/// Formas que acepta RARS y que no son sintaxis de GNU as.
#[test]
fn rars_eqv_is_a_textual_substitution() {
    let src = "
        .eqv N 10
        .eqv M, N
        .eqv PTR s0
        .eqv FRAME 4(sp)
        .eqv MSG \"hola\"
        .eqv PAIR 7, 8
        .data
        m: .ascii MSG
        p: .word PAIR
        .text
        li PTR, M
        sw PTR, FRAME
    ";
    assert_eq!(dis(src), ["addi s0, zero, 10", "sw s0, 4(sp)"]);
    assert_eq!(data(src, 12), *b"hola\x07\0\0\0\x08\0\0\0");
    assert_eq!(error(".eqv A").2, "falta el valor de «A»");
    assert_eq!(error(".eqv t0 5").1, 6);
    // El error señala dónde se usa el nombre.
    let (line, col, _) = error(".eqv F 4(sp)\naddi a0, F, 1");
    assert_eq!((line, col), (2, 10));
    // Ni una definición enorme ni miles de usos agotan la memoria.
    let bomb = format!(
        ".eqv A {}1\n.data\n{}",
        "1,".repeat(5000),
        ".byte A\n".repeat(1000)
    );
    assert!(error(&bomb).2.contains("demasiado"));
}

#[test]
fn rars_data_lists() {
    let words = |src: &str, want: &[i32]| {
        let bytes: Vec<u8> = want.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(data(src, bytes.len()), bytes, "{src}");
    };
    words(".data\n.word 1 2 3", &[1, 2, 3]);
    words(".data\n.word 1 2 -3 +4", &[1, 2, -3, 4]);
    words(".data\n.word 5 - 3, 5-3, (5 -3)", &[2, 2, 2]);
    words(
        ".data\nx: .word 1, 2, # fila\n 3, 4\n\n -5 6\n.word 7",
        &[1, 2, 3, 4, -5, 6, 7],
    );
    assert_eq!(data(".data\n.asciz \"ab\" \"c\"\n\"d\"", 7), *b"ab\0c\0d\0");
    assert_eq!(data(".data\n.byte 'a' 'b'\n'c'", 3), *b"abc");
    // Fuera de una lista, un número suelto sigue siendo un error.
    assert_eq!(error(".data\n.word 1\n.text\n2").0, 4);
    assert_eq!(error("nop\n2").0, 2);
}

#[test]
fn rars_align_moves_the_label_before_it() {
    let addr = |src: &str| asm(src).symbols["arr"] - DATA_BASE;
    assert_eq!(addr(".data\n.asciz \"abc?\"\narr: .align 2\n.space 4"), 8);
    assert_eq!(addr(".data\n.asciz \"abc?\"\narr:\n.align 2\n.space 4"), 8);
    // GNU as: la etiqueta queda antes del relleno.
    assert_eq!(addr(".data\n.byte 1\narr: .balign 4\n.space 4"), 1);
}

#[test]
fn rars_section_addresses() {
    let p = asm(".data 0x10010000\nx: .word 9\n.text 0x00400000\nla a0, x\n.text 0x400010\nf: nop");
    assert_eq!(p.symbols["x"], 0x1001_0000);
    assert_eq!(p.symbols["f"], TEXT_BASE + 16);
    assert_eq!(
        p.build_memory(false).read_u32(TEXT_BASE + 8),
        0x13,
        "el hueco se rellena con nop"
    );
    for bad in [
        ".data 0x20000000",
        ".data 0",
        ".text 0x400002",
        ".data 0x10000004\n.data 0x10000000",
        ".bss 0x10000000",
        ".data -1",
    ] {
        error(bad);
    }
}

#[test]
fn rars_pseudo_instructions_and_immediates() {
    let cases: &[(&str, &[&str])] = &[
        ("b 8", &["jal zero, 8"]),
        ("sext.b a0, a1", &["slli a0, a1, 24", "srai a0, a0, 24"]),
        ("sext.h a0, a1", &["slli a0, a1, 16", "srai a0, a0, 16"]),
        ("zext.h a0, a1", &["slli a0, a1, 16", "srli a0, a0, 16"]),
        ("jr t0, 8", &["jalr zero, 8(t0)"]),
        ("jalr t0, 4", &["jalr ra, 4(t0)"]),
        ("jalr t0, t1", &["jalr t0, 0(t1)"]),
        ("sw t1, -100", &["sw t1, -100(zero)"]),
        ("andi a0, a0, 0xFFFFFFF0", &["andi a0, a0, -16"]),
        ("xori a0, a0, 0xffffffff", &["xori a0, a0, -1"]),
        ("lw a0, 0xfffffffc(sp)", &["lw a0, -4(sp)"]),
        ("addi a0, a0, 0xfffff800", &["addi a0, a0, -2048"]),
    ];
    for (src, want) in cases {
        assert_eq!(dis(src), *want, "{src}");
    }
    for bad in [
        "andi a0, a0, 0xfffff7ff",
        "andi a0, a0, 2048",
        "sw t0, x\nx: nop",
    ] {
        error(bad);
    }
}

#[test]
fn undefined_symbols_are_reported_next_to_syntax_errors() {
    let e = assemble(
        "li a0,1\n\tbeq a0,a1,noexiste\n\tj nada\n\tbadop\n\tj 1f\n\tcsrr a0, mcycle\n\tj ok\nok:",
    )
    .expect_err("hay errores");
    let at: Vec<_> = e.iter().map(|e| (e.line, e.column)).collect();
    assert_eq!(at, [(2, 12), (3, 4), (4, 2), (5, 4)]);
    // Sin errores en cascada cuando lo que falla es la definición.
    let e = assemble(".equ N 5\nli a0, N").expect_err("falta la coma");
    assert_eq!(e.len(), 1);
    let src = format!("j fin\n{}fin: nop", "badop\n".repeat(500));
    let e = assemble(&src).expect_err("hay errores");
    assert!(e.iter().all(|e| !e.message.contains("fin")));
}

#[test]
fn a_bad_base_register_is_named() {
    assert_eq!(
        error("lw a0, 4(b1)"),
        (1, 10, "se esperaba un registro".into())
    );
    assert_eq!(
        error("lw a0, 0(5)"),
        (1, 10, "se esperaba un registro".into())
    );
    assert_eq!(error("lw a0, 4(sp").2, "se esperaba «)»");
}

#[test]
fn addresses_outside_the_section_do_not_overflow() {
    let src = ".data\narr: .word 1,2,3\n.equ prev, arr-4\n.text\nla t0, prev\nlw a0, 4(t0)";
    assert_eq!(run_single(&asm(src)).arch.regs[10], 1);
    let _ = assemble(
        ".data\narr: .word 1\n.equ big, arr+(0x7fffffff<<32)+0xffffffff\n.text\nla t0, big",
    );
}
