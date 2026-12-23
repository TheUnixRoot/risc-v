//! Decodificación, codificación y semántica pura de RV32I + RV32M + Zicsr.
//!
//! Todo lo que hay aquí son funciones puras: tanto el ejecutor monociclo como el
//! pipeline las comparten, así que la semántica de cada instrucción existe una sola vez.

use serde::Serialize;

/// Formato de codificación de una instrucción.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Format {
    R,
    I,
    /// Desplazamientos inmediatos (`shamt` de 5 bits + `funct7`).
    Shift,
    S,
    B,
    U,
    J,
    /// CSR con operando registro.
    Csr,
    /// CSR con inmediato de 5 bits sin signo.
    CsrImm,
    /// Sin operandos: `ECALL`, `EBREAK`, `MRET` y `WFI`.
    Sys,
    Fence,
}

macro_rules! ops {
    ($($var:ident $mn:literal $fmt:ident $opc:literal $f3:literal $f7:literal;)*) => {
        /// Operaciones soportadas.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
        pub enum Op { $($var),* }

        impl Op {
            /// Todas las operaciones, en el orden de la tabla.
            pub const ALL: &'static [Op] = &[$(Op::$var),*];

            pub fn mnemonic(self) -> &'static str {
                match self { $(Op::$var => $mn),* }
            }

            pub fn format(self) -> Format {
                match self { $(Op::$var => Format::$fmt),* }
            }

            /// `(opcode, funct3, funct7)`.
            pub const fn encoding(self) -> (u32, u32, u32) {
                match self { $(Op::$var => ($opc, $f3, $f7)),* }
            }

            pub fn from_mnemonic(s: &str) -> Option<Op> {
                match s { $($mn => Some(Op::$var),)* _ => None }
            }
        }
    };
}

ops! {
    Lui    "lui"    U     0x37 0 0;
    Auipc  "auipc"  U     0x17 0 0;
    Jal    "jal"    J     0x6F 0 0;
    Jalr   "jalr"   I     0x67 0 0;
    Beq    "beq"    B     0x63 0 0;
    Bne    "bne"    B     0x63 1 0;
    Blt    "blt"    B     0x63 4 0;
    Bge    "bge"    B     0x63 5 0;
    Bltu   "bltu"   B     0x63 6 0;
    Bgeu   "bgeu"   B     0x63 7 0;
    Lb     "lb"     I     0x03 0 0;
    Lh     "lh"     I     0x03 1 0;
    Lw     "lw"     I     0x03 2 0;
    Lbu    "lbu"    I     0x03 4 0;
    Lhu    "lhu"    I     0x03 5 0;
    Sb     "sb"     S     0x23 0 0;
    Sh     "sh"     S     0x23 1 0;
    Sw     "sw"     S     0x23 2 0;
    Addi   "addi"   I     0x13 0 0;
    Slti   "slti"   I     0x13 2 0;
    Sltiu  "sltiu"  I     0x13 3 0;
    Xori   "xori"   I     0x13 4 0;
    Ori    "ori"    I     0x13 6 0;
    Andi   "andi"   I     0x13 7 0;
    Slli   "slli"   Shift 0x13 1 0x00;
    Srli   "srli"   Shift 0x13 5 0x00;
    Srai   "srai"   Shift 0x13 5 0x20;
    Add    "add"    R     0x33 0 0x00;
    Sub    "sub"    R     0x33 0 0x20;
    Sll    "sll"    R     0x33 1 0x00;
    Slt    "slt"    R     0x33 2 0x00;
    Sltu   "sltu"   R     0x33 3 0x00;
    Xor    "xor"    R     0x33 4 0x00;
    Srl    "srl"    R     0x33 5 0x00;
    Sra    "sra"    R     0x33 5 0x20;
    Or     "or"     R     0x33 6 0x00;
    And    "and"    R     0x33 7 0x00;
    Fence  "fence"  Fence 0x0F 0 0;
    Ecall  "ecall"  Sys   0x73 0 0;
    Ebreak "ebreak" Sys   0x73 0 0;
    Mret   "mret"   Sys   0x73 0 0;
    Wfi    "wfi"    Sys   0x73 0 0;
    Mul    "mul"    R     0x33 0 0x01;
    Mulh   "mulh"   R     0x33 1 0x01;
    Mulhsu "mulhsu" R     0x33 2 0x01;
    Mulhu  "mulhu"  R     0x33 3 0x01;
    Div    "div"    R     0x33 4 0x01;
    Divu   "divu"   R     0x33 5 0x01;
    Rem    "rem"    R     0x33 6 0x01;
    Remu   "remu"   R     0x33 7 0x01;
    Csrrw  "csrrw"  Csr    0x73 1 0;
    Csrrs  "csrrs"  Csr    0x73 2 0;
    Csrrc  "csrrc"  Csr    0x73 3 0;
    Csrrwi "csrrwi" CsrImm 0x73 5 0;
    Csrrsi "csrrsi" CsrImm 0x73 6 0;
    Csrrci "csrrci" CsrImm 0x73 7 0;
}

impl Op {
    pub fn is_load(self) -> bool {
        matches!(self, Op::Lb | Op::Lh | Op::Lw | Op::Lbu | Op::Lhu)
    }
    pub fn is_store(self) -> bool {
        matches!(self, Op::Sb | Op::Sh | Op::Sw)
    }
    /// Salto condicional.
    pub fn is_branch(self) -> bool {
        self.format() == Format::B
    }
    pub fn is_jump(self) -> bool {
        matches!(self, Op::Jal | Op::Jalr)
    }
    pub fn is_csr(self) -> bool {
        matches!(self.format(), Format::Csr | Format::CsrImm)
    }
    /// Instrucciones que se resuelven en WB (ECALL, EBREAK, MRET, WFI y CSR).
    pub fn is_system(self) -> bool {
        self.format() == Format::Sys || self.is_csr()
    }
    /// `funct12` de las instrucciones de formato `Sys`.
    fn funct12(self) -> u32 {
        match self {
            Op::Ebreak => 0x001,
            Op::Mret => 0x302,
            Op::Wfi => 0x105,
            _ => 0,
        }
    }
    /// Bytes que mueve un acceso a memoria (0 si no accede).
    pub fn access_width(self) -> u32 {
        match self {
            Op::Lb | Op::Lbu | Op::Sb => 1,
            Op::Lh | Op::Lhu | Op::Sh => 2,
            Op::Lw | Op::Sw => 4,
            _ => 0,
        }
    }
}

/// Instrucción decodificada. Los campos que el formato no usa valen 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Instr {
    pub op: Op,
    pub rd: u8,
    pub rs1: u8,
    pub rs2: u8,
    /// Inmediato ya extendido en signo. En `U` contiene los 20 bits altos ya desplazados;
    /// en `Shift` el `shamt`; en `CsrImm` el `uimm`.
    pub imm: i32,
    pub csr: u16,
}

impl Instr {
    pub fn new(op: Op, rd: u8, rs1: u8, rs2: u8, imm: i32) -> Self {
        Instr {
            op,
            rd,
            rs1,
            rs2,
            imm,
            csr: 0,
        }
    }

    pub fn csr(op: Op, rd: u8, csr: u16, rs1: u8, uimm: i32) -> Self {
        Instr {
            op,
            rd,
            rs1,
            rs2: 0,
            imm: uimm,
            csr,
        }
    }

    /// Registros fuente que la instrucción lee realmente (sin `x0`).
    pub fn sources(&self) -> [Option<u8>; 2] {
        let nz = |r: u8| (r != 0).then_some(r);
        match self.op.format() {
            Format::R | Format::S | Format::B => [nz(self.rs1), nz(self.rs2)],
            Format::I | Format::Shift | Format::Csr => [nz(self.rs1), None],
            _ => [None, None],
        }
    }

    /// Registro destino (sin `x0`). `ECALL` cuenta como productor de `a0`, que es donde
    /// el entorno deja el resultado del servicio.
    pub fn dest(&self) -> Option<u8> {
        match self.op.format() {
            Format::S | Format::B | Format::Fence => None,
            Format::Sys => (self.op == Op::Ecall).then_some(10),
            _ => (self.rd != 0).then_some(self.rd),
        }
    }

    /// Codifica la instrucción. Los campos fuera de rango se truncan: validar el rango
    /// es responsabilidad del ensamblador.
    pub fn encode(&self) -> u32 {
        let (opc, f3, f7) = self.op.encoding();
        let rd = (self.rd as u32 & 31) << 7;
        let rs1 = (self.rs1 as u32 & 31) << 15;
        let rs2 = (self.rs2 as u32 & 31) << 20;
        let f3 = f3 << 12;
        let imm = self.imm as u32;
        match self.op.format() {
            Format::R => opc | rd | f3 | rs1 | rs2 | (f7 << 25),
            Format::I => opc | rd | f3 | rs1 | (imm << 20),
            Format::Shift => opc | rd | f3 | rs1 | ((imm & 31) << 20) | (f7 << 25),
            Format::S => opc | ((imm & 31) << 7) | f3 | rs1 | rs2 | (((imm >> 5) & 0x7F) << 25),
            Format::B => {
                opc | (((imm >> 11) & 1) << 7)
                    | (((imm >> 1) & 0xF) << 8)
                    | f3
                    | rs1
                    | rs2
                    | (((imm >> 5) & 0x3F) << 25)
                    | (((imm >> 12) & 1) << 31)
            }
            Format::U => opc | rd | (imm & 0xFFFF_F000),
            Format::J => {
                opc | rd
                    | (imm & 0x000F_F000)
                    | (((imm >> 11) & 1) << 20)
                    | (((imm >> 1) & 0x3FF) << 21)
                    | (((imm >> 20) & 1) << 31)
            }
            Format::Csr => opc | rd | f3 | rs1 | ((self.csr as u32) << 20),
            Format::CsrImm => opc | rd | f3 | ((imm & 31) << 15) | ((self.csr as u32) << 20),
            Format::Sys => opc | (self.op.funct12() << 20),
            // `imm` lleva los campos fm/pred/succ.
            Format::Fence => opc | (imm << 20),
        }
    }
}

/// Decodifica una palabra; `None` si es una instrucción ilegal.
pub fn decode(raw: u32) -> Option<Instr> {
    let rd = ((raw >> 7) & 31) as u8;
    let rs1 = ((raw >> 15) & 31) as u8;
    let rs2 = ((raw >> 20) & 31) as u8;
    let f3 = (raw >> 12) & 7;
    let f7 = raw >> 25;
    let imm_i = (raw as i32) >> 20;

    let instr = match raw & 0x7F {
        0x37 => Instr::new(Op::Lui, rd, 0, 0, (raw & 0xFFFF_F000) as i32),
        0x17 => Instr::new(Op::Auipc, rd, 0, 0, (raw & 0xFFFF_F000) as i32),
        0x6F => {
            let imm = (((raw as i32) >> 31) << 20)
                | (raw & 0x000F_F000) as i32
                | (((raw >> 20) & 1) << 11) as i32
                | (((raw >> 21) & 0x3FF) << 1) as i32;
            Instr::new(Op::Jal, rd, 0, 0, imm)
        }
        0x67 if f3 == 0 => Instr::new(Op::Jalr, rd, rs1, 0, imm_i),
        0x63 => {
            let op = match f3 {
                0 => Op::Beq,
                1 => Op::Bne,
                4 => Op::Blt,
                5 => Op::Bge,
                6 => Op::Bltu,
                7 => Op::Bgeu,
                _ => return None,
            };
            let imm = (((raw as i32) >> 31) << 12)
                | (((raw >> 7) & 1) << 11) as i32
                | (((raw >> 25) & 0x3F) << 5) as i32
                | (((raw >> 8) & 0xF) << 1) as i32;
            Instr::new(op, 0, rs1, rs2, imm)
        }
        0x03 => {
            let op = match f3 {
                0 => Op::Lb,
                1 => Op::Lh,
                2 => Op::Lw,
                4 => Op::Lbu,
                5 => Op::Lhu,
                _ => return None,
            };
            Instr::new(op, rd, rs1, 0, imm_i)
        }
        0x23 => {
            let op = match f3 {
                0 => Op::Sb,
                1 => Op::Sh,
                2 => Op::Sw,
                _ => return None,
            };
            let imm = (((raw as i32) >> 25) << 5) | ((raw >> 7) & 31) as i32;
            Instr::new(op, 0, rs1, rs2, imm)
        }
        0x13 => {
            let shamt = rs2 as i32;
            let (op, imm) = match (f3, f7) {
                (0, _) => (Op::Addi, imm_i),
                (2, _) => (Op::Slti, imm_i),
                (3, _) => (Op::Sltiu, imm_i),
                (4, _) => (Op::Xori, imm_i),
                (6, _) => (Op::Ori, imm_i),
                (7, _) => (Op::Andi, imm_i),
                (1, 0x00) => (Op::Slli, shamt),
                (5, 0x00) => (Op::Srli, shamt),
                (5, 0x20) => (Op::Srai, shamt),
                _ => return None,
            };
            Instr::new(op, rd, rs1, 0, imm)
        }
        0x33 => {
            let op = match (f7, f3) {
                (0x00, 0) => Op::Add,
                (0x20, 0) => Op::Sub,
                (0x00, 1) => Op::Sll,
                (0x00, 2) => Op::Slt,
                (0x00, 3) => Op::Sltu,
                (0x00, 4) => Op::Xor,
                (0x00, 5) => Op::Srl,
                (0x20, 5) => Op::Sra,
                (0x00, 6) => Op::Or,
                (0x00, 7) => Op::And,
                (0x01, 0) => Op::Mul,
                (0x01, 1) => Op::Mulh,
                (0x01, 2) => Op::Mulhsu,
                (0x01, 3) => Op::Mulhu,
                (0x01, 4) => Op::Div,
                (0x01, 5) => Op::Divu,
                (0x01, 6) => Op::Rem,
                (0x01, 7) => Op::Remu,
                _ => return None,
            };
            Instr::new(op, rd, rs1, rs2, 0)
        }
        // La especificación obliga a ignorar rd/rs1 y a tratar los `fm` reservados como FENCE.
        0x0F if f3 == 0 => Instr::new(Op::Fence, 0, 0, 0, (raw >> 20) as i32),
        0x73 => {
            let csr = (raw >> 20) as u16;
            match f3 {
                0 if raw == 0x0000_0073 => Instr::new(Op::Ecall, 0, 0, 0, 0),
                0 if raw == 0x0010_0073 => Instr::new(Op::Ebreak, 0, 0, 0, 0),
                0 if raw == 0x3020_0073 => Instr::new(Op::Mret, 0, 0, 0, 0),
                0 if raw == 0x1050_0073 => Instr::new(Op::Wfi, 0, 0, 0, 0),
                1 => Instr::csr(Op::Csrrw, rd, csr, rs1, 0),
                2 => Instr::csr(Op::Csrrs, rd, csr, rs1, 0),
                3 => Instr::csr(Op::Csrrc, rd, csr, rs1, 0),
                5 => Instr::csr(Op::Csrrwi, rd, csr, 0, rs1 as i32),
                6 => Instr::csr(Op::Csrrsi, rd, csr, 0, rs1 as i32),
                7 => Instr::csr(Op::Csrrci, rd, csr, 0, rs1 as i32),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(instr)
}

/// Operación aritmético-lógica (variante registro o inmediato; `b` es el segundo operando).
pub fn alu(op: Op, a: u32, b: u32) -> u32 {
    let (sa, sb) = (a as i32, b as i32);
    match op {
        Op::Add | Op::Addi => a.wrapping_add(b),
        Op::Sub => a.wrapping_sub(b),
        Op::Sll | Op::Slli => a << (b & 0x1F),
        Op::Slt | Op::Slti => (sa < sb) as u32,
        Op::Sltu | Op::Sltiu => (a < b) as u32,
        Op::Xor | Op::Xori => a ^ b,
        Op::Srl | Op::Srli => a >> (b & 0x1F),
        Op::Sra | Op::Srai => (sa >> (b & 0x1F)) as u32,
        Op::Or | Op::Ori => a | b,
        Op::And | Op::Andi => a & b,
        Op::Mul => a.wrapping_mul(b),
        Op::Mulh => ((sa as i64 * sb as i64) >> 32) as u32,
        Op::Mulhsu => ((sa as i64 * b as i64) >> 32) as u32,
        Op::Mulhu => ((a as u64 * b as u64) >> 32) as u32,
        Op::Div if b == 0 => u32::MAX,
        Op::Div => sa.wrapping_div(sb) as u32,
        Op::Divu => a.checked_div(b).unwrap_or(u32::MAX),
        Op::Rem if b == 0 => a,
        Op::Rem => sa.wrapping_rem(sb) as u32,
        Op::Remu => a.checked_rem(b).unwrap_or(a),
        _ => 0,
    }
}

/// Condición de un salto condicional.
pub fn branch_taken(op: Op, a: u32, b: u32) -> bool {
    match op {
        Op::Beq => a == b,
        Op::Bne => a != b,
        Op::Blt => (a as i32) < (b as i32),
        Op::Bge => (a as i32) >= (b as i32),
        Op::Bltu => a < b,
        Op::Bgeu => a >= b,
        _ => false,
    }
}

/// Extiende a 32 bits el dato leído por una carga.
pub fn extend_load(op: Op, raw: u32) -> u32 {
    match op {
        Op::Lb => raw as u8 as i8 as i32 as u32,
        Op::Lh => raw as u16 as i16 as i32 as u32,
        Op::Lbu => raw & 0xFF,
        Op::Lhu => raw & 0xFFFF,
        _ => raw,
    }
}

/// Resultado de la etapa de ejecución.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ExecOut {
    /// Resultado de la ALU: valor para `rd`, o dirección efectiva en cargas y almacenamientos.
    pub result: u32,
    /// Dirección de la siguiente instrucción.
    pub next_pc: u32,
    /// El flujo de control se desvía (salto tomado o incondicional).
    pub taken: bool,
}

/// Ejecuta la parte combinacional de una instrucción.
pub fn execute(i: &Instr, pc: u32, a: u32, b: u32) -> ExecOut {
    let seq = pc.wrapping_add(4);
    let imm = i.imm as u32;
    let (result, next_pc, taken) = match i.op.format() {
        Format::U if i.op == Op::Lui => (imm, seq, false),
        Format::U => (pc.wrapping_add(imm), seq, false),
        Format::J => (seq, pc.wrapping_add(imm), true),
        Format::B => {
            let taken = branch_taken(i.op, a, b);
            (0, if taken { pc.wrapping_add(imm) } else { seq }, taken)
        }
        Format::I if i.op == Op::Jalr => (seq, a.wrapping_add(imm) & !1, true),
        Format::I if i.op.is_load() => (a.wrapping_add(imm), seq, false),
        Format::S => (a.wrapping_add(imm), seq, false),
        Format::I | Format::Shift => (alu(i.op, a, imm), seq, false),
        Format::R => (alu(i.op, a, b), seq, false),
        // Operando de la CSR; la lectura-modificación se hace en WB.
        Format::Csr => (a, seq, false),
        Format::CsrImm => (imm, seq, false),
        Format::Sys | Format::Fence => (0, seq, false),
    };
    ExecOut {
        result,
        next_pc,
        taken,
    }
}

/// Nombres ABI de los 32 registros.
pub const ABI_NAMES: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

/// Traduce `x0..x31`, un nombre ABI o `fp` a su número de registro.
pub fn parse_register(name: &str) -> Option<u8> {
    if name == "fp" {
        return Some(8);
    }
    if let Some(i) = ABI_NAMES.iter().position(|n| *n == name) {
        return Some(i as u8);
    }
    let digits = name.strip_prefix('x')?;
    let canonical = digits.len() == 1 || !digits.starts_with('0');
    if !canonical || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u8>().ok().filter(|n| *n < 32)
}

pub const MSTATUS: u16 = 0x300;
pub const MIE: u16 = 0x304;
pub const MTVEC: u16 = 0x305;
pub const MSCRATCH: u16 = 0x340;
pub const MEPC: u16 = 0x341;
pub const MCAUSE: u16 = 0x342;
pub const MTVAL: u16 = 0x343;
pub const MIP: u16 = 0x344;

/// CSR con nombre que conoce el simulador.
pub const CSR_NAMES: [(&str, u16); 14] = [
    ("cycle", 0xC00),
    ("time", 0xC01),
    ("instret", 0xC02),
    ("cycleh", 0xC80),
    ("timeh", 0xC81),
    ("instreth", 0xC82),
    ("mstatus", MSTATUS),
    ("mie", MIE),
    ("mtvec", MTVEC),
    ("mscratch", MSCRATCH),
    ("mepc", MEPC),
    ("mcause", MCAUSE),
    ("mtval", MTVAL),
    ("mip", MIP),
];

pub fn csr_name(addr: u16) -> Option<&'static str> {
    CSR_NAMES.iter().find(|(_, a)| *a == addr).map(|(n, _)| *n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_inverts_encode_for_every_op() {
        for &op in Op::ALL {
            let cases: Vec<Instr> = match op.format() {
                Format::R => vec![Instr::new(op, 31, 17, 9, 0), Instr::new(op, 1, 0, 31, 0)],
                Format::I => [-2048, -1, 0, 1, 2047]
                    .map(|v| Instr::new(op, 5, 30, 0, v))
                    .to_vec(),
                Format::Shift => [0, 1, 31].map(|v| Instr::new(op, 5, 30, 0, v)).to_vec(),
                Format::S => [-2048, -1, 0, 31, 32, 2047]
                    .map(|v| Instr::new(op, 0, 30, 21, v))
                    .to_vec(),
                Format::B => [-4096, -2, 0, 2, 2048, 4094]
                    .map(|v| Instr::new(op, 0, 30, 21, v))
                    .to_vec(),
                Format::U => [0x1000, i32::MIN, -4096]
                    .map(|v| Instr::new(op, 7, 0, 0, v))
                    .to_vec(),
                Format::J => [-1048576, -2, 0, 2048, 4096, 1048574]
                    .map(|v| Instr::new(op, 1, 0, 0, v))
                    .to_vec(),
                Format::Csr => vec![Instr::csr(op, 3, 0xC82, 4, 0)],
                Format::CsrImm => vec![Instr::csr(op, 3, 0x340, 0, 31)],
                Format::Sys => vec![Instr::new(op, 0, 0, 0, 0)],
                Format::Fence => vec![Instr::new(op, 0, 0, 0, 0xFF)],
            };
            for c in cases {
                assert_eq!(decode(c.encode()), Some(c), "{op:?} {:#010x}", c.encode());
            }
        }
    }

    #[test]
    fn reserved_encodings_are_illegal() {
        for raw in [
            0x0000_0000, // todo ceros
            0xFFFF_FFFF, // todo unos
            0x0000_2063, // branch funct3=2
            0x0000_3003, // ld (RV64)
            0x0000_6003, // lwu (RV64)
            0x0000_3023, // sd (RV64)
            0x0200_1013, // slli con shamt[5]=1
            0x4000_1013, // slli con funct7=0x20
            0x4000_1033, // sll con funct7=0x20
            0x0000_1067, // jalr funct3=1
            0x0000_100F, // fence.i (Zifencei no implementada)
            0x0020_0073, // uret
            0x1020_0073, // sret
            0x3020_00F3, // mret con rd != 0
            0x1050_8073, // wfi con rs1 != 0
            0x0000_0173, // ecall con rd != 0
            0x0000_4073, // system funct3=4
        ] {
            assert_eq!(decode(raw), None, "{raw:#010x}");
        }
    }

    #[test]
    fn register_names() {
        assert_eq!(parse_register("zero"), Some(0));
        assert_eq!(parse_register("fp"), Some(8));
        assert_eq!(parse_register("s0"), Some(8));
        assert_eq!(parse_register("t6"), Some(31));
        assert_eq!(parse_register("x31"), Some(31));
        for bad in ["x32", "x01", "x", "s12", "a8", "t7", "x-1", "x+1", ""] {
            assert_eq!(parse_register(bad), None, "{bad}");
        }
    }
}
