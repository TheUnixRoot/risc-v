//! Estado arquitectónico común a los dos motores de ejecución.

use crate::cache::MemorySystem;
use crate::config::SimConfig;
use crate::ecall::{self, Console, Heap, Outcome};
use crate::isa::{Instr, Op};
use crate::memory::{MemFault, SegmentKind};
use crate::program::Program;
use serde::Serialize;
use std::fmt;

/// Excepción que detiene la simulación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trap {
    IllegalInstruction {
        raw: u32,
    },
    /// CSR inexistente o escritura en una CSR de solo lectura.
    IllegalCsr {
        csr: u16,
    },
    /// Destino de salto no alineado a 4 bytes.
    MisalignedTarget {
        target: u32,
    },
    Memory(MemFault),
    UnknownEcall {
        code: u32,
    },
    /// Se alcanzó el final de `.text`. No es un error: termina el programa.
    EndOfText,
}

impl fmt::Display for Trap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trap::IllegalInstruction { raw } => write!(f, "instrucción ilegal 0x{raw:08x}"),
            Trap::IllegalCsr { csr } => {
                write!(
                    f,
                    "acceso ilegal a la CSR 0x{csr:03x} (inexistente o de solo lectura)"
                )
            }
            Trap::MisalignedTarget { target } => {
                write!(f, "destino de salto no alineado: 0x{target:08x}")
            }
            Trap::Memory(m) => m.fmt(f),
            Trap::UnknownEcall { code } => write!(f, "ecall no soportado: a7={code}"),
            Trap::EndOfText => write!(f, "fin del código"),
        }
    }
}

/// Motivo de parada definitiva.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Halt {
    Exit { code: i32 },
    EndOfText,
    Trap { pc: u32, trap: Trap },
}

impl fmt::Display for Halt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Halt::Exit { code } => write!(f, "programa terminado con código {code}"),
            Halt::EndOfText => write!(f, "programa terminado: fin del código sin exit"),
            Halt::Trap { pc, trap } => write!(f, "excepción en pc=0x{pc:08x}: {trap}"),
        }
    }
}

/// Escritura en el banco de registros durante el último tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RegWrite {
    pub reg: u8,
    pub old: u32,
    pub new: u32,
}

/// Registros, memoria, consola y contadores.
#[derive(Clone)]
pub struct Arch {
    pub regs: [u32; 32],
    pub sys: MemorySystem,
    pub console: Console,
    pub heap: Heap,
    pub mscratch: u32,
    pub cycle: u64,
    pub instret: u64,
    pub halt: Option<Halt>,
    /// El último tick retiró un `EBREAK`.
    pub ebreak: bool,
    pub reg_write: Option<RegWrite>,
    text_end: Option<u32>,
}

impl Arch {
    pub fn new(program: &Program, cfg: &SimConfig) -> Self {
        let mut regs = [0; 32];
        for &(r, v) in &program.initial_regs {
            regs[r as usize & 31] = v;
        }
        regs[0] = 0;
        let heap_end = program
            .segments
            .iter()
            .find(|s| s.kind == SegmentKind::Heap)
            .map_or(program.heap_start, |s| s.end().min(u32::MAX as u64) as u32);
        Arch {
            regs,
            sys: MemorySystem::new(
                program.build_memory(cfg.allow_misaligned),
                &cfg.l1i,
                &cfg.l1d,
            ),
            console: Console::default(),
            heap: Heap {
                start: program.heap_start,
                brk: program.heap_start,
                end: heap_end,
            },
            mscratch: 0,
            cycle: 0,
            instret: 0,
            halt: None,
            ebreak: false,
            reg_write: None,
            text_end: program.text_end,
        }
    }

    pub fn write_reg(&mut self, rd: u8, value: u32) {
        if rd != 0 {
            let old = std::mem::replace(&mut self.regs[rd as usize], value);
            self.reg_write = Some(RegWrite {
                reg: rd,
                old,
                new: value,
            });
        }
    }

    /// Busca la palabra en `pc`, distinguiendo el final del código de un acceso inválido.
    pub fn fetch(&mut self, pc: u32) -> Result<(u32, u32), Trap> {
        if Some(pc) == self.text_end {
            return Err(Trap::EndOfText);
        }
        self.sys.fetch(pc, self.cycle).map_err(Trap::Memory)
    }

    /// Detiene la simulación por una excepción en `pc`.
    pub fn take_trap(&mut self, pc: u32, trap: Trap) {
        self.halt = Some(match trap {
            Trap::EndOfText => Halt::EndOfText,
            trap => Halt::Trap { pc, trap },
        });
    }

    /// Ejecuta `ECALL`, `EBREAK` o una instrucción CSR en el punto de retirada.
    /// Devuelve el valor destinado a `rd` (o a `a0` en `ECALL`), si lo hay.
    ///
    /// `elapsed` son los ciclos completados antes del actual: lo que lee `cycle`.
    pub fn commit_system(
        &mut self,
        i: &Instr,
        operand: u32,
        elapsed: u64,
    ) -> Result<Option<u32>, Trap> {
        match i.op {
            Op::Ebreak => {
                self.ebreak = true;
                Ok(None)
            }
            Op::Ecall => {
                match ecall::handle(&self.regs, &self.sys, &mut self.console, &mut self.heap)? {
                    Outcome::Continue(v) => Ok(v),
                    Outcome::Exit(code) => {
                        self.halt = Some(Halt::Exit { code });
                        Ok(None)
                    }
                }
            }
            _ => self.csr(i, operand, elapsed).map(Some),
        }
    }

    fn csr(&mut self, i: &Instr, operand: u32, elapsed: u64) -> Result<u32, Trap> {
        let illegal = Trap::IllegalCsr { csr: i.csr };
        // CSRRS/CSRRC con rs1=x0 (o uimm=0) no escriben, según la especificación.
        let writes = matches!(i.op, Op::Csrrw | Op::Csrrwi) || i.rs1 != 0 || i.imm != 0;
        if writes && i.csr >> 10 == 0b11 {
            return Err(illegal);
        }
        let old = match i.csr {
            0xC00 => elapsed as u32,
            0xC80 => (elapsed >> 32) as u32,
            0xC01 => self.sys.soc.mtime() as u32,
            0xC81 => (self.sys.soc.mtime() >> 32) as u32,
            0xC02 => self.instret as u32,
            0xC82 => (self.instret >> 32) as u32,
            0x340 => self.mscratch,
            _ => return Err(illegal),
        };
        if writes {
            self.mscratch = match i.op {
                Op::Csrrw | Op::Csrrwi => operand,
                Op::Csrrs | Op::Csrrsi => old | operand,
                _ => old & !operand,
            };
        }
        Ok(old)
    }
}
