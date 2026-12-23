//! Predicción de saltos.
//!
//! - `AlwaysNotTaken`: siempre se busca `pc + 4`; todo salto tomado cuesta 2 ciclos.
//! - `OneBit` / `TwoBitSaturating`: tabla de historia (BHT) consultada en ID, donde también se
//!   calcula el destino. Un salto tomado bien predicho (o un `JAL`) cuesta 1 ciclo.
//! - `BtbTwoBit`: además guarda destinos en un BTB consultado en IF: acierto a coste cero.

use crate::config::PredictorKind;
use crate::isa::{Instr, Op};
use serde::Serialize;

const BHT_ENTRIES: usize = 256;
const BTB_ENTRIES: usize = 64;
/// Estado inicial de los contadores de 2 bits: débilmente no tomado.
const WEAK_NOT_TAKEN: u8 = 1;

#[derive(Clone, Copy)]
struct BtbEntry {
    pc: u32,
    target: u32,
    is_jump: bool,
}

#[derive(Clone)]
pub struct Predictor {
    kind: PredictorKind,
    bht: Vec<u8>,
    /// Último salto que actualizó cada contador (solo para mostrarlo).
    owner: Vec<Option<u32>>,
    btb: Vec<Option<BtbEntry>>,
}

/// Entrada del predictor para inspección.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct PredictorEntry {
    pub pc: u32,
    /// Contador: 0-1 con un bit, 0-3 con dos.
    pub counter: u8,
    pub predicts_taken: bool,
    /// Destino guardado en el BTB.
    pub target: Option<u32>,
}

impl Predictor {
    pub fn new(kind: PredictorKind) -> Self {
        let initial = match kind {
            PredictorKind::TwoBitSaturating | PredictorKind::BtbTwoBit => WEAK_NOT_TAKEN,
            _ => 0,
        };
        Predictor {
            kind,
            bht: vec![initial; BHT_ENTRIES],
            owner: vec![None; BHT_ENTRIES],
            btb: vec![None; BTB_ENTRIES],
        }
    }

    pub fn kind(&self) -> PredictorKind {
        self.kind
    }

    fn slot(pc: u32) -> usize {
        (pc >> 2) as usize % BHT_ENTRIES
    }

    fn predicts_taken(&self, pc: u32) -> bool {
        let c = self.bht[Self::slot(pc)];
        match self.kind {
            PredictorKind::AlwaysNotTaken => false,
            PredictorKind::OneBit => c == 1,
            PredictorKind::TwoBitSaturating | PredictorKind::BtbTwoBit => c >= 2,
        }
    }

    fn btb_target(&self, pc: u32) -> Option<BtbEntry> {
        self.btb[(pc >> 2) as usize % BTB_ENTRIES].filter(|e| e.pc == pc)
    }

    /// Predicción en IF: destino si se espera un salto tomado.
    pub fn at_fetch(&self, pc: u32) -> Option<u32> {
        if self.kind != PredictorKind::BtbTwoBit {
            return None;
        }
        let e = self.btb_target(pc)?;
        (e.is_jump || self.predicts_taken(pc)).then_some(e.target)
    }

    /// Predicción en ID, una vez decodificada la instrucción.
    pub fn at_decode(&self, pc: u32, i: &Instr) -> Option<u32> {
        let has_adder = matches!(
            self.kind,
            PredictorKind::OneBit | PredictorKind::TwoBitSaturating
        );
        let taken = i.op == Op::Jal || (i.op.is_branch() && self.predicts_taken(pc));
        (has_adder && taken).then(|| pc.wrapping_add(i.imm as u32))
    }

    /// Entrena el predictor con el resultado real, conocido en EX.
    pub fn update(&mut self, pc: u32, i: &Instr, taken: bool, target: u32) {
        if self.kind == PredictorKind::AlwaysNotTaken {
            return;
        }
        if i.op.is_branch() {
            let slot = Self::slot(pc);
            let max = if self.kind == PredictorKind::OneBit {
                1
            } else {
                3
            };
            let c = &mut self.bht[slot];
            *c = if taken {
                (*c + 1).min(max)
            } else {
                c.saturating_sub(1)
            };
            self.owner[slot] = Some(pc);
        }
        if self.kind == PredictorKind::BtbTwoBit && taken {
            self.btb[(pc >> 2) as usize % BTB_ENTRIES] = Some(BtbEntry {
                pc,
                target,
                is_jump: i.op.is_jump(),
            });
        }
    }

    /// Entradas que han visto algún salto, ordenadas por dirección.
    pub fn entries(&self) -> Vec<PredictorEntry> {
        let mut out: Vec<PredictorEntry> = self
            .owner
            .iter()
            .flatten()
            .map(|&pc| PredictorEntry {
                pc,
                counter: self.bht[Self::slot(pc)],
                predicts_taken: self.predicts_taken(pc),
                target: self.btb_target(pc).map(|e| e.target),
            })
            .collect();
        out.extend(
            self.btb
                .iter()
                .flatten()
                .filter(|e| e.is_jump)
                .map(|e| PredictorEntry {
                    pc: e.pc,
                    counter: 3,
                    predicts_taken: true,
                    target: Some(e.target),
                }),
        );
        out.sort_by_key(|e| e.pc);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accuracy(kind: PredictorKind, pattern: &[bool]) -> usize {
        let mut p = Predictor::new(kind);
        let i = Instr::new(Op::Beq, 0, 1, 2, 8);
        let hit = |p: &Predictor| match kind {
            PredictorKind::BtbTwoBit => p.at_fetch(0x40).is_some(),
            _ => p.at_decode(0x40, &i).is_some(),
        };
        pattern
            .iter()
            .filter(|&&t| {
                let ok = hit(&p) == t;
                p.update(0x40, &i, t, 0x48);
                ok
            })
            .count()
    }

    #[test]
    fn loop_and_alternating_patterns() {
        let mut twice = vec![true; 9];
        twice.push(false);
        twice.extend_from_within(..);
        // Dos ejecuciones de un bucle de 10 vueltas.
        assert_eq!(accuracy(PredictorKind::AlwaysNotTaken, &twice), 2);
        assert_eq!(accuracy(PredictorKind::OneBit, &twice), 16);
        assert_eq!(accuracy(PredictorKind::TwoBitSaturating, &twice), 17);
        assert_eq!(accuracy(PredictorKind::BtbTwoBit, &twice), 17);

        let alternating: Vec<bool> = (0..100).map(|i| i % 2 == 1).collect();
        assert_eq!(accuracy(PredictorKind::OneBit, &alternating), 1);
        assert_eq!(accuracy(PredictorKind::TwoBitSaturating, &alternating), 50);
        assert_eq!(accuracy(PredictorKind::BtbTwoBit, &alternating), 50);
    }
}
