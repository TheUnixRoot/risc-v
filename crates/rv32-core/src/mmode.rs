//! Modo máquina: CSR de control, entrada en el manejador y vuelta con `MRET`.
//!
//! Solo existe el modo M, con `mtvec` directo. `mtvec = 0` (el valor inicial) significa «sin
//! manejador»: las excepciones detienen el programa y `ECALL` atiende los servicios de RARS.

use crate::isa::{MCAUSE, MEPC, MIE, MIP, MSTATUS, MTVAL, MTVEC};
use crate::machine::Trap;
use crate::memory::{AccessKind, MemFault};
use crate::soc::{MIP_EXTERNAL, MIP_TIMER};
use serde::Serialize;

/// `mstatus.MIE`: interrupciones habilitadas.
pub const MSTATUS_MIE: u32 = 1 << 3;
/// `mstatus.MPIE`: valor de `MIE` antes del último trap.
pub const MSTATUS_MPIE: u32 = 1 << 7;
/// `mstatus.MPP`: siempre 3, porque solo hay modo M.
const MSTATUS_MPP: u32 = 0b11 << 11;
/// Bit de `mcause` que distingue las interrupciones.
pub const INTERRUPT: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, Default)]
pub struct MachineCsrs {
    /// Bits `MIE` y `MPIE`.
    mstatus: u32,
    pub mie: u32,
    pub mtvec: u32,
    pub mepc: u32,
    pub mcause: u32,
    pub mtval: u32,
    /// Excepciones e interrupciones atendidas.
    pub traps_taken: u64,
}

impl MachineCsrs {
    pub fn mstatus(&self) -> u32 {
        self.mstatus | MSTATUS_MPP
    }

    /// Valor de una CSR; `pending` es lo que lee `mip`. `None` si no existe.
    pub fn read(&self, csr: u16, pending: u32) -> Option<u32> {
        Some(match csr {
            MSTATUS => self.mstatus(),
            MIE => self.mie,
            MTVEC => self.mtvec,
            MEPC => self.mepc,
            MCAUSE => self.mcause,
            MTVAL => self.mtval,
            MIP => pending,
            _ => return None,
        })
    }

    /// Escribe una CSR existente. Los bits no implementados se ignoran, y `mip` entera: sus bits
    /// los controlan los periféricos.
    pub fn write(&mut self, csr: u16, v: u32) {
        match csr {
            MSTATUS => self.mstatus = v & (MSTATUS_MIE | MSTATUS_MPIE),
            MIE => self.mie = v & (MIP_TIMER | MIP_EXTERNAL),
            MTVEC => self.mtvec = v & !3,
            MEPC => self.mepc = v & !3,
            MCAUSE => self.mcause = v,
            MTVAL => self.mtval = v,
            _ => {}
        }
    }

    /// Causa de la interrupción que toca atender, si hay alguna. La externa tiene prioridad.
    pub fn interrupt(&self, pending: u32) -> Option<u32> {
        let active = self.mie & pending;
        if active == 0 || self.mstatus & MSTATUS_MIE == 0 {
            return None;
        }
        let code = if active & MIP_EXTERNAL != 0 { 11 } else { 7 };
        Some(INTERRUPT | code)
    }

    /// ¿Podría aceptarse alguna interrupción si llegara ahora?
    pub fn interruptible(&self) -> bool {
        self.mie != 0 && self.mstatus & MSTATUS_MIE != 0
    }

    /// Entra en el manejador guardando `pc` en `mepc`. Devuelve su dirección.
    pub fn enter(&mut self, pc: u32, cause: u32, tval: u32) -> u32 {
        self.mepc = pc;
        self.mcause = cause;
        self.mtval = tval;
        self.mstatus = if self.mstatus & MSTATUS_MIE != 0 {
            MSTATUS_MPIE
        } else {
            0
        };
        self.traps_taken += 1;
        self.mtvec
    }

    /// `MRET`: restaura `MIE` y devuelve la dirección de retorno.
    pub fn leave(&mut self) -> u32 {
        let enabled = self.mstatus & MSTATUS_MPIE != 0;
        self.mstatus = MSTATUS_MPIE | if enabled { MSTATUS_MIE } else { 0 };
        self.mepc
    }

    pub fn view(&self, mscratch: u32, mip: u32) -> MachineView {
        MachineView {
            mstatus: self.mstatus(),
            mie: self.mie,
            mip,
            mtvec: self.mtvec,
            mscratch,
            mepc: self.mepc,
            mcause: self.mcause,
            mtval: self.mtval,
        }
    }
}

/// `(mcause, mtval)` de una excepción. `None` para el final del código, que no es una excepción
/// sino el fin del programa.
pub fn cause(trap: &Trap, raw: u32) -> Option<(u32, u32)> {
    Some(match *trap {
        Trap::MisalignedTarget { target } => (0, target),
        Trap::IllegalInstruction { .. } | Trap::IllegalCsr { .. } => (2, raw),
        Trap::MachineEcall | Trap::UnknownEcall { .. } => (11, 0),
        Trap::Memory(fault) => {
            let (addr, access, misaligned) = match fault {
                MemFault::Misaligned { addr, access, .. } => (addr, access, true),
                MemFault::Unmapped { addr, access, .. }
                | MemFault::Protection { addr, access, .. } => (addr, access, false),
            };
            let code = match access {
                AccessKind::Fetch => 0,
                AccessKind::Load => 4,
                AccessKind::Store => 6,
            };
            (code + !misaligned as u32, addr)
        }
        Trap::EndOfText => return None,
    })
}

/// CSR de modo máquina para la interfaz.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MachineView {
    pub mstatus: u32,
    pub mie: u32,
    pub mip: u32,
    pub mtvec: u32,
    pub mscratch: u32,
    pub mepc: u32,
    pub mcause: u32,
    pub mtval: u32,
}
