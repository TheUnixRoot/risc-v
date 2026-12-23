//! Imagen de un programa listo para simular, venga del ensamblador o de un ELF.

use crate::memory::{
    Memory, Segment, SegmentKind, DATA_BASE, DATA_MAX, HEAP_SIZE, STACK_SIZE, STACK_TOP,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramKind {
    Asm,
    Elf,
}

/// Una instrucción del listado `PC → línea → desensamblado`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ListingEntry {
    pub pc: u32,
    pub raw: u32,
    pub disasm: String,
    /// Línea del fuente (desde 1), si la hay.
    pub line: Option<u32>,
    /// Texto de la instrucción original tal y como se escribió.
    pub source: Option<String>,
    /// Etiqueta definida en esta dirección.
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub kind: ProgramKind,
    pub entry: u32,
    pub segments: Vec<Segment>,
    /// Contenido inicial de la memoria.
    pub init: Vec<(u32, Vec<u8>)>,
    /// Dirección que sigue a la última instrucción: llegar a ella termina el programa.
    pub text_end: Option<u32>,
    pub heap_start: u32,
    pub initial_regs: Vec<(u8, u32)>,
    pub listing: Vec<ListingEntry>,
    pub symbols: BTreeMap<String, u32>,
}

impl Program {
    /// Programa mínimo a partir de palabras de código (tests y herramientas).
    pub fn from_words(base: u32, words: &[u32]) -> Self {
        let size = words.len() as u32 * 4;
        let text = Segment {
            kind: SegmentKind::Text,
            base,
            size,
            writable: false,
            executable: true,
        };
        let mut segments = vec![text];
        segments.extend(default_data_segments());
        Program {
            kind: ProgramKind::Asm,
            entry: base,
            segments,
            init: vec![(base, words.iter().flat_map(|w| w.to_le_bytes()).collect())],
            text_end: Some(base + size),
            heap_start: DATA_BASE + DATA_MAX,
            initial_regs: vec![(2, INITIAL_SP), (3, INITIAL_GP)],
            listing: Vec::new(),
            symbols: BTreeMap::new(),
        }
    }

    /// Memoria inicial del programa.
    pub fn build_memory(&self, allow_misaligned: bool) -> Memory {
        let mut mem = Memory::new(self.segments.clone(), allow_misaligned);
        for (addr, bytes) in &self.init {
            mem.write_bytes(*addr, bytes);
        }
        mem
    }
}

/// `sp` inicial, alineado a 16 bytes como exige el ABI.
pub const INITIAL_SP: u32 = STACK_TOP - 16;
/// `gp` inicial (convención de RARS: `.data + 0x8000`).
pub const INITIAL_GP: u32 = DATA_BASE + 0x8000;

/// Segmentos Data, Heap y Stack de un programa ensamblado.
pub fn default_data_segments() -> Vec<Segment> {
    let rw = |kind, base, size| Segment {
        kind,
        base,
        size,
        writable: true,
        executable: false,
    };
    vec![
        rw(SegmentKind::Data, DATA_BASE, DATA_MAX),
        rw(SegmentKind::Heap, DATA_BASE + DATA_MAX, HEAP_SIZE),
        rw(SegmentKind::Stack, STACK_TOP - STACK_SIZE, STACK_SIZE),
    ]
}
