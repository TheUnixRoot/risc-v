//! Desensamblador: de palabra de 32 bits a texto legible.

use crate::isa::{csr_name, decode, Format, Instr, Op, ABI_NAMES};
use std::collections::BTreeMap;

/// Nombre a mostrar para cada dirección.
pub type SymbolMap = BTreeMap<u32, String>;

fn fence_set(bits: u32) -> String {
    let names = [(8, 'i'), (4, 'o'), (2, 'r'), (1, 'w')];
    let s: String = names
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, c)| *c)
        .collect();
    if s.is_empty() {
        "0".into()
    } else {
        s
    }
}

fn render(i: &Instr, target: impl Fn(i32) -> String) -> String {
    let m = i.op.mnemonic();
    let r = |n: u8| ABI_NAMES[n as usize & 31];
    let (rd, rs1, rs2, imm) = (r(i.rd), r(i.rs1), r(i.rs2), i.imm);
    let csr = || csr_name(i.csr).map_or_else(|| format!("0x{:03x}", i.csr), str::to_owned);
    match i.op.format() {
        Format::R => format!("{m} {rd}, {rs1}, {rs2}"),
        Format::I if i.op.is_load() || i.op == Op::Jalr => format!("{m} {rd}, {imm}({rs1})"),
        Format::I | Format::Shift => format!("{m} {rd}, {rs1}, {imm}"),
        Format::S => format!("{m} {rs2}, {imm}({rs1})"),
        Format::B => format!("{m} {rs1}, {rs2}, {}", target(imm)),
        Format::U => format!("{m} {rd}, 0x{:x}", imm as u32 >> 12),
        Format::J => format!("{m} {rd}, {}", target(imm)),
        Format::Csr => format!("{m} {rd}, {}, {rs1}", csr()),
        Format::CsrImm => format!("{m} {rd}, {}, {imm}", csr()),
        Format::Sys => m.to_owned(),
        Format::Fence => {
            let v = imm as u32;
            format!("{m} {}, {}", fence_set(v >> 4 & 15), fence_set(v & 15))
        }
    }
}

/// Desensambla sin contexto: los saltos muestran su desplazamiento relativo, de forma que el
/// texto puede volver a ensamblarse. Una palabra ilegal se muestra como `.word`.
pub fn disassemble(raw: u32) -> String {
    match decode(raw) {
        Some(i) => render(&i, |off| off.to_string()),
        None => format!(".word 0x{raw:08x}"),
    }
}

/// Desensambla conociendo `pc` y los símbolos: los saltos muestran la dirección de destino.
pub fn disassemble_at(raw: u32, pc: u32, symbols: &SymbolMap) -> String {
    let Some(i) = decode(raw) else {
        return format!(".word 0x{raw:08x}");
    };
    render(&i, |off| {
        let addr = pc.wrapping_add(off as u32);
        match symbols.range(..=addr).next_back() {
            Some((base, name)) if *base == addr => format!("0x{addr:08x} <{name}>"),
            _ => format!("0x{addr:08x}"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_words() {
        let cases = [
            (0x0000_0013, "addi zero, zero, 0"),
            (0xFFC1_0113, "addi sp, sp, -4"),
            (0x0041_2503, "lw a0, 4(sp)"),
            (0x0051_2623, "sw t0, 12(sp)"),
            (0x1234_52B7, "lui t0, 0x12345"),
            (0x0000_8067, "jalr zero, 0(ra)"),
            (0xFE62_9CE3, "bne t0, t1, -8"),
            (0x4052_D293, "srai t0, t0, 5"),
            (0x02B5_0533, "mul a0, a0, a1"),
            (0xC000_2573, "csrrs a0, cycle, zero"),
            (0x0FF0_000F, "fence iorw, iorw"),
            (0x0000_0073, "ecall"),
            (0x0010_0073, "ebreak"),
            (0x3020_0073, "mret"),
            (0x1050_0073, "wfi"),
            (0x3000_1073, "csrrw zero, mstatus, zero"),
            (0x0000_0000, ".word 0x00000000"),
        ];
        for (raw, text) in cases {
            assert_eq!(disassemble(raw), text);
        }
    }

    #[test]
    fn targets_use_symbols() {
        let syms = SymbolMap::from([(0x3F8, "loop".to_owned())]);
        assert_eq!(
            disassemble_at(0xFE62_9CE3, 0x400, &syms),
            "bne t0, t1, 0x000003f8 <loop>"
        );
        assert_eq!(
            disassemble_at(0xFE62_9CE3, 0x404, &syms),
            "bne t0, t1, 0x000003fc"
        );
    }
}
