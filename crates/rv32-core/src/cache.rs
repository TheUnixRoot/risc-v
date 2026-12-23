//! Cachés L1 con datos reales y sistema de memoria que las conecta con la RAM.
//!
//! Las líneas almacenan bytes de verdad: con *write-back* la RAM queda obsoleta hasta el
//! desalojo o el `flush`, igual que en hardware, y un error de coherencia se manifiesta como
//! un resultado incorrecto en lugar de quedar oculto en las estadísticas.
//!
//! Modelo temporal: un acierto no añade ciclos; cada línea transferida (relleno o desalojo
//! de línea sucia) añade `miss_penalty_cycles`. Las escrituras de una palabra a RAM
//! (*write-through* o fallo sin *write-allocate*) van a un búfer de escritura ideal: 0 ciclos.

use crate::config::{CacheConfig, Replacement, WritePolicy};
use crate::memory::{AccessKind, MemFault, Memory};
use crate::soc::Soc;
use serde::Serialize;
use std::collections::VecDeque;

#[derive(Clone, Copy, Default)]
struct Line {
    valid: bool,
    dirty: bool,
    tag: u32,
    last_used: u64,
    filled_at: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CacheStats {
    pub accesses: u64,
    pub hits: u64,
    pub misses: u64,
    pub read_misses: u64,
    pub write_misses: u64,
    pub evictions: u64,
    pub writebacks: u64,
}

impl CacheStats {
    pub fn hit_rate(&self) -> Option<f64> {
        (self.accesses > 0).then(|| self.hits as f64 / self.accesses as f64)
    }
}

/// Desglose del último acceso.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CacheAccess {
    pub cycle: u64,
    pub kind: AccessKind,
    pub address: u32,
    pub tag: u32,
    pub index: u32,
    pub offset: u32,
    pub hit: bool,
    /// Vía usada; `None` si el fallo no trajo la línea (sin *write-allocate*).
    pub way: Option<u32>,
    pub evicted_tag: Option<u32>,
    pub writeback: bool,
    pub stall_cycles: u32,
}

/// Metadatos de una línea para inspección.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LineView {
    pub set: u32,
    pub way: u32,
    pub valid: bool,
    pub dirty: bool,
    pub tag: u32,
    /// 0 = la última en ser desalojada; el rango más alto es la próxima víctima.
    /// Ordena por uso (LRU) o por antigüedad de llegada (FIFO).
    pub lru_rank: u32,
}

/// Estado serializable de una caché.
#[derive(Clone, Debug, Serialize)]
pub struct CacheView {
    pub config: CacheConfig,
    pub tag_bits: u32,
    pub index_bits: u32,
    pub offset_bits: u32,
    pub stats: CacheStats,
    pub hit_rate: Option<f64>,
    pub last_access: Option<CacheAccess>,
    pub lines: Vec<LineView>,
}

enum Chunk<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

#[derive(Clone)]
pub struct Cache {
    cfg: CacheConfig,
    lines: Vec<Line>,
    data: Vec<u8>,
    clock: u64,
    rng: u32,
    stats: CacheStats,
    last: Option<CacheAccess>,
}

impl Cache {
    pub fn new(cfg: CacheConfig) -> Self {
        let n = (cfg.num_sets * cfg.ways) as usize;
        Cache {
            lines: vec![Line::default(); n],
            data: vec![0; n * cfg.line_size_bytes as usize],
            cfg,
            clock: 0,
            rng: 0x2545_F491,
            stats: CacheStats::default(),
            last: None,
        }
    }

    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    pub fn last_access(&self) -> Option<&CacheAccess> {
        self.last.as_ref()
    }

    fn offset_bits(&self) -> u32 {
        self.cfg.line_size_bytes.trailing_zeros()
    }
    fn index_bits(&self) -> u32 {
        self.cfg.num_sets.trailing_zeros()
    }

    /// `(tag, index, offset)`.
    pub fn split(&self, addr: u32) -> (u32, u32, u32) {
        let (ob, ib) = (self.offset_bits(), self.index_bits());
        (
            addr >> (ob + ib),
            (addr >> ob) & (self.cfg.num_sets - 1),
            addr & (self.cfg.line_size_bytes - 1),
        )
    }

    fn line_base(&self, tag: u32, index: u32) -> u32 {
        ((tag << self.index_bits()) | index) << self.offset_bits()
    }

    fn find(&self, tag: u32, index: u32) -> Option<u32> {
        (0..self.cfg.ways).find(|w| {
            let l = &self.lines[(index * self.cfg.ways + w) as usize];
            l.valid && l.tag == tag
        })
    }

    fn data_range(&self, slot: usize) -> std::ops::Range<usize> {
        let n = self.cfg.line_size_bytes as usize;
        slot * n..(slot + 1) * n
    }

    fn pick_victim(&mut self, index: u32) -> u32 {
        let ways = self.cfg.ways;
        let set = (index * ways) as usize;
        let lines = &self.lines[set..set + ways as usize];
        if let Some(free) = lines.iter().position(|l| !l.valid) {
            return free as u32;
        }
        let oldest = |key: fn(&Line) -> u64| {
            let min = lines.iter().enumerate().min_by_key(|(_, l)| key(l));
            min.map_or(0, |(i, _)| i as u32)
        };
        match self.cfg.replacement {
            Replacement::Lru => oldest(|l| l.last_used),
            Replacement::Fifo => oldest(|l| l.filled_at),
            Replacement::Random => {
                // xorshift32 con semilla fija: aleatorio pero reproducible.
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 17;
                self.rng ^= self.rng << 5;
                self.rng % ways
            }
        }
    }

    /// Acceso contenido en una única línea. Devuelve los ciclos de penalización.
    fn access(
        &mut self,
        ram: &mut Memory,
        addr: u32,
        kind: AccessKind,
        cycle: u64,
        mut chunk: Chunk,
    ) -> u32 {
        self.clock += 1;
        let (tag, index, offset) = self.split(addr);
        let mut trace = CacheAccess {
            cycle,
            kind,
            address: addr,
            tag,
            index,
            offset,
            hit: true,
            way: None,
            evicted_tag: None,
            writeback: false,
            stall_cycles: 0,
        };
        self.stats.accesses += 1;

        let way = match self.find(tag, index) {
            Some(w) => {
                self.stats.hits += 1;
                Some(w)
            }
            None => {
                trace.hit = false;
                self.stats.misses += 1;
                let is_write = matches!(chunk, Chunk::Write(_));
                if is_write {
                    self.stats.write_misses += 1;
                } else {
                    self.stats.read_misses += 1;
                }
                (!is_write || self.cfg.write_allocate)
                    .then(|| self.fill(ram, tag, index, &mut trace))
            }
        };
        trace.way = way;

        if let Some(w) = way {
            let slot = (index * self.cfg.ways + w) as usize;
            let base = slot * self.cfg.line_size_bytes as usize + offset as usize;
            self.lines[slot].last_used = self.clock;
            match &mut chunk {
                Chunk::Read(out) => out.copy_from_slice(&self.data[base..base + out.len()]),
                Chunk::Write(src) => {
                    self.data[base..base + src.len()].copy_from_slice(src);
                    if self.cfg.write_policy == WritePolicy::WriteBack {
                        self.lines[slot].dirty = true;
                    }
                }
            }
        }
        if let Chunk::Write(src) = chunk {
            if way.is_none() || self.cfg.write_policy == WritePolicy::WriteThrough {
                ram.write_bytes(addr, src);
            }
        }
        self.last = Some(trace);
        trace.stall_cycles
    }

    /// Desaloja una víctima si hace falta y trae la línea pedida.
    fn fill(&mut self, ram: &mut Memory, tag: u32, index: u32, trace: &mut CacheAccess) -> u32 {
        let way = self.pick_victim(index);
        let slot = (index * self.cfg.ways + way) as usize;
        let range = self.data_range(slot);
        let victim = self.lines[slot];
        if victim.valid {
            self.stats.evictions += 1;
            trace.evicted_tag = Some(victim.tag);
            if victim.dirty {
                self.stats.writebacks += 1;
                trace.writeback = true;
                trace.stall_cycles += self.cfg.miss_penalty_cycles;
                ram.write_bytes(self.line_base(victim.tag, index), &self.data[range.clone()]);
            }
        }
        ram.read_bytes(self.line_base(tag, index), &mut self.data[range]);
        trace.stall_cycles += self.cfg.miss_penalty_cycles;
        self.lines[slot] = Line {
            valid: true,
            dirty: false,
            tag,
            last_used: self.clock,
            filled_at: self.clock,
        };
        way
    }

    /// Byte presente en la caché, sin alterar su estado.
    fn peek(&self, addr: u32) -> Option<u8> {
        let (tag, index, offset) = self.split(addr);
        let way = self.find(tag, index)?;
        let slot = (index * self.cfg.ways + way) as usize;
        Some(self.data[self.data_range(slot).start + offset as usize])
    }

    /// Vuelca las líneas sucias a RAM y las deja limpias.
    fn flush(&mut self, ram: &mut Memory) {
        for slot in 0..self.lines.len() {
            let line = self.lines[slot];
            if line.valid && line.dirty {
                let base = self.line_base(line.tag, slot as u32 / self.cfg.ways);
                ram.write_bytes(base, &self.data[self.data_range(slot)]);
                self.lines[slot].dirty = false;
                self.stats.writebacks += 1;
            }
        }
    }

    pub fn view(&self) -> CacheView {
        let ways = self.cfg.ways;
        let key = |l: &Line| match self.cfg.replacement {
            Replacement::Fifo => l.filled_at,
            _ => l.last_used,
        };
        let mut lines = Vec::with_capacity(self.lines.len());
        for (s, set) in self.lines.chunks(ways as usize).enumerate() {
            for (w, l) in set.iter().enumerate() {
                let newer = set
                    .iter()
                    .filter(|o| o.valid && l.valid && key(o) > key(l))
                    .count();
                lines.push(LineView {
                    set: s as u32,
                    way: w as u32,
                    valid: l.valid,
                    dirty: l.dirty,
                    tag: l.tag,
                    lru_rank: newer as u32,
                });
            }
        }
        CacheView {
            tag_bits: 32 - self.offset_bits() - self.index_bits(),
            index_bits: self.index_bits(),
            offset_bits: self.offset_bits(),
            stats: self.stats,
            hit_rate: self.stats.hit_rate(),
            last_access: self.last,
            lines,
            config: self.cfg.clone(),
        }
    }
}

/// Escritura arquitectónica reciente (instrucción *store* completada).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct WriteRecord {
    pub cycle: u64,
    pub addr: u32,
    pub width: u32,
    pub old: u32,
    pub new: u32,
}

const WRITE_LOG: usize = 32;

/// RAM + cachés + periféricos: todo acceso del procesador pasa por aquí.
#[derive(Clone)]
pub struct MemorySystem {
    pub ram: Memory,
    pub soc: Soc,
    l1i: Option<Cache>,
    l1d: Option<Cache>,
    writes: VecDeque<WriteRecord>,
}

impl MemorySystem {
    pub fn new(ram: Memory, l1i: &CacheConfig, l1d: &CacheConfig) -> Self {
        let make = |c: &CacheConfig| c.enabled.then(|| Cache::new(c.clone()));
        MemorySystem {
            soc: Soc::new(ram.segments()),
            ram,
            l1i: make(l1i),
            l1d: make(l1d),
            writes: VecDeque::new(),
        }
    }

    pub fn l1i(&self) -> Option<&Cache> {
        self.l1i.as_ref()
    }
    pub fn l1d(&self) -> Option<&Cache> {
        self.l1d.as_ref()
    }

    /// Últimas escrituras, de la más antigua a la más reciente.
    pub fn recent_writes(&self) -> impl Iterator<Item = &WriteRecord> {
        self.writes.iter()
    }

    /// Busca una instrucción. Devuelve `(palabra, ciclos de penalización)`.
    pub fn fetch(&mut self, pc: u32, cycle: u64) -> Result<(u32, u32), MemFault> {
        self.ram.check(pc, 4, AccessKind::Fetch)?;
        Ok(Self::read(
            &mut self.ram,
            self.l1i.as_mut(),
            pc,
            4,
            AccessKind::Fetch,
            cycle,
        ))
    }

    /// Comprueba una carga o un almacenamiento, sea en RAM o en un periférico.
    pub fn check(&self, addr: u32, width: u32, access: AccessKind) -> Result<(), MemFault> {
        if self.soc.claims(addr) {
            self.soc.check(addr, width, access)
        } else {
            self.ram.check(addr, width, access)
        }
    }

    /// ¿Hay algo en `addr`, sea memoria o un periférico?
    pub fn is_mapped(&self, addr: u32) -> bool {
        self.ram.segment_at(addr).is_some()
            || self.soc.claims(addr) && self.soc.check(addr, 1, AccessKind::Load).is_ok()
    }

    /// Lee `width` bytes (sin extender el signo).
    pub fn load(&mut self, addr: u32, width: u32, cycle: u64) -> Result<(u32, u32), MemFault> {
        self.check(addr, width, AccessKind::Load)?;
        if self.soc.claims(addr) {
            return Ok((self.soc.read(addr, width), 0));
        }
        Ok(Self::read(
            &mut self.ram,
            self.l1d.as_mut(),
            addr,
            width,
            AccessKind::Load,
            cycle,
        ))
    }

    fn read(
        ram: &mut Memory,
        cache: Option<&mut Cache>,
        addr: u32,
        width: u32,
        kind: AccessKind,
        cycle: u64,
    ) -> (u32, u32) {
        let mut buf = [0u8; 4];
        let bytes = &mut buf[..width as usize];
        let mut stall = 0;
        match cache {
            None => ram.read_bytes(addr, bytes),
            Some(c) => {
                let split = line_split(c, addr, width);
                let (lo, hi) = bytes.split_at_mut(split);
                stall += c.access(ram, addr, kind, cycle, Chunk::Read(lo));
                if !hi.is_empty() {
                    stall += c.access(ram, addr + split as u32, kind, cycle, Chunk::Read(hi));
                }
            }
        }
        (u32::from_le_bytes(buf), stall)
    }

    /// Escribe los `width` bytes bajos de `value`. Devuelve los ciclos de penalización.
    pub fn store(
        &mut self,
        addr: u32,
        width: u32,
        value: u32,
        cycle: u64,
    ) -> Result<u32, MemFault> {
        self.check(addr, width, AccessKind::Store)?;
        let old = self.peek(addr, width);
        if self.soc.claims(addr) {
            self.soc.write(addr, width, value);
            self.log_write(cycle, addr, width, old, value);
            return Ok(0);
        }
        let buf = value.to_le_bytes();
        let bytes = &buf[..width as usize];
        let mut stall = 0;
        match self.l1d.as_mut() {
            None => self.ram.write_bytes(addr, bytes),
            Some(c) => {
                let split = line_split(c, addr, width);
                let (lo, hi) = bytes.split_at(split);
                let (ram, kind) = (&mut self.ram, AccessKind::Store);
                stall += c.access(ram, addr, kind, cycle, Chunk::Write(lo));
                if !hi.is_empty() {
                    stall += c.access(ram, addr + split as u32, kind, cycle, Chunk::Write(hi));
                }
            }
        }
        self.log_write(cycle, addr, width, old, value);
        Ok(stall)
    }

    fn log_write(&mut self, cycle: u64, addr: u32, width: u32, old: u32, value: u32) {
        if self.writes.len() == WRITE_LOG {
            self.writes.pop_front();
        }
        self.writes.push_back(WriteRecord {
            cycle,
            addr,
            width,
            old,
            new: value & (u32::MAX >> (32 - 8 * width)),
        });
    }

    /// Valor arquitectónico (coherente con L1D) sin alterar cachés ni estadísticas.
    pub fn peek(&self, addr: u32, width: u32) -> u32 {
        let mut buf = [0; 4];
        self.peek_bytes(addr, &mut buf[..width as usize]);
        u32::from_le_bytes(buf)
    }

    pub fn peek_bytes(&self, addr: u32, out: &mut [u8]) {
        self.ram.read_bytes(addr, out);
        for (i, b) in out.iter_mut().enumerate() {
            let a = addr.wrapping_add(i as u32);
            if self.soc.claims(a) {
                *b = self.soc.peek_byte(a);
            } else if let Some(v) = self.l1d.as_ref().and_then(|c| c.peek(a)) {
                *b = v;
            }
        }
    }

    /// Vuelca L1D a RAM.
    pub fn flush(&mut self) {
        if let Some(c) = self.l1d.as_mut() {
            c.flush(&mut self.ram);
        }
    }
}

/// Bytes del acceso que caen en la primera línea.
fn line_split(c: &Cache, addr: u32, width: u32) -> usize {
    let (_, _, off) = c.split(addr);
    width.min(c.cfg.line_size_bytes - off) as usize
}
