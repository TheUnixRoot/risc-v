//! Ejecutor monociclo: modo de ejecución y oráculo de referencia del pipeline.

use crate::config::SimConfig;
use crate::isa::{decode, execute, extend_load, Instr, Op};
use crate::machine::{Arch, Trap};
use crate::program::Program;
use serde::Serialize;

/// Última instrucción ejecutada.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Executed {
    pub pc: u32,
    pub raw: u32,
    pub stall_cycles: u32,
}

#[derive(Clone)]
pub struct SingleCycle {
    pub arch: Arch,
    pub pc: u32,
    pub last: Option<Executed>,
    /// Ciclos perdidos por fallos de L1I y de L1D.
    pub icache_stalls: u64,
    pub dcache_stalls: u64,
    /// Ciclos de espera en `WFI`.
    pub idle_cycles: u64,
    /// `pc` está en una `WFI` ya buscada que espera una interrupción.
    waiting: bool,
}

impl SingleCycle {
    pub fn new(program: &Program, cfg: &SimConfig) -> Self {
        SingleCycle {
            arch: Arch::new(program, cfg),
            pc: program.entry,
            last: None,
            icache_stalls: 0,
            dcache_stalls: 0,
            idle_cycles: 0,
            waiting: false,
        }
    }

    /// Hay una `WFI` empezada, a la espera de una interrupción.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Ejecuta una instrucción completa, o un ciclo de espera de `WFI`. No hace nada si el
    /// programa ha terminado.
    ///
    /// Las interrupciones se aceptan al acabar una instrucción: `pc` pasa a ser el manejador.
    pub fn tick(&mut self) {
        if self.arch.halt.is_some() {
            return;
        }
        self.arch.reg_write = None;
        self.arch.ebreak = false;
        let elapsed = self.arch.cycle;
        self.arch.sys.soc.now = elapsed;
        self.arch.cycle += 1;
        let pc = self.pc;
        let mut raw = 0;
        let (icache, dcache) = (self.icache_stalls, self.dcache_stalls);
        match self.run_one(pc, elapsed, &mut raw) {
            Ok(Some(next)) => {
                self.arch.instret += 1;
                if self.arch.halt.is_none() {
                    self.pc = next;
                }
            }
            Ok(None) => self.idle_cycles += 1,
            Err(trap) => {
                if let Some(handler) = self.arch.take_trap(pc, raw, trap) {
                    self.pc = handler;
                }
            }
        }
        let stall = self.icache_stalls - icache + self.dcache_stalls - dcache;
        self.arch.cycle += stall;
        self.arch.sys.soc.now = self.arch.cycle;
        if self.arch.halt.is_none() && !self.waiting {
            if let Some(handler) = self.arch.take_interrupt(self.pc) {
                self.pc = handler;
            }
        }
        self.last = Some(Executed {
            pc,
            raw,
            stall_cycles: stall as u32,
        });
    }

    /// Devuelve la dirección de la siguiente instrucción, o `None` si `WFI` sigue esperando.
    fn run_one(&mut self, pc: u32, elapsed: u64, raw: &mut u32) -> Result<Option<u32>, Trap> {
        if self.waiting {
            // Ya se buscó en el primer ciclo de espera.
            *raw = self.last.map_or(0, |l| l.raw);
            self.waiting = self.arch.must_wait();
            return Ok((!self.waiting).then_some(pc.wrapping_add(4)));
        }
        let arch = &mut self.arch;
        let (word, fetch_stall) = arch.fetch(pc)?;
        *raw = word;
        self.icache_stalls += fetch_stall as u64;
        let i: Instr = decode(word).ok_or(Trap::IllegalInstruction { raw: word })?;
        match i.op {
            Op::Wfi if arch.must_wait() => {
                self.waiting = true;
                return Ok(None);
            }
            Op::Mret => return Ok(Some(arch.csrs.leave())),
            _ => {}
        }
        let (a, b) = (arch.regs[i.rs1 as usize], arch.regs[i.rs2 as usize]);
        let out = execute(&i, pc, a, b);
        if out.taken && out.next_pc % 4 != 0 {
            return Err(Trap::MisalignedTarget {
                target: out.next_pc,
            });
        }
        let width = i.op.access_width();
        let cycle = arch.cycle;
        let value = if i.op.is_load() {
            let (v, s) = arch
                .sys
                .load(out.result, width, cycle)
                .map_err(Trap::Memory)?;
            self.dcache_stalls += s as u64;
            Some(extend_load(i.op, v))
        } else if i.op.is_store() {
            self.dcache_stalls += arch
                .sys
                .store(out.result, width, b, cycle)
                .map_err(Trap::Memory)? as u64;
            None
        } else if i.op.is_system() {
            arch.commit_system(&i, out.result, elapsed)?
        } else {
            Some(out.result)
        };
        if let (Some(rd), Some(v)) = (i.dest(), value) {
            arch.write_reg(rd, v);
        }
        Ok(Some(out.next_pc))
    }
}
