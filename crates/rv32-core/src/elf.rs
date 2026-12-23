//! Cargador de ejecutables ELF32 RISC-V little-endian enlazados estáticamente.

use crate::disasm::{disassemble_at, SymbolMap};
use crate::memory::{Segment, SegmentKind, HEAP_SIZE, STACK_SIZE, STACK_TOP};
use crate::program::{ListingEntry, Program, ProgramKind, INITIAL_SP};
use std::collections::BTreeMap;
use std::fmt;

/// `e_machine` de RISC-V.
pub const EM_RISCV: u16 = 243;
/// Memoria total máxima de los segmentos cargables.
const MAX_IMAGE: u64 = 16 << 20;
/// Instrucciones máximas en el listado.
const MAX_LISTING: usize = 1 << 16;
/// Segmentos cargables: un ejecutable normal tiene menos de diez.
const MAX_SEGMENTS: usize = 64;
/// Límites de la tabla de símbolos. Los nombres pueden solaparse dentro del fichero, así que
/// sin ellos un ELF pequeño podría describir gigabytes de texto.
const MAX_SYMBOLS: usize = 1 << 16;
const MAX_NAME: usize = 255;
const PT_LOAD: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHF_EXECINSTR: u32 = 4;
const EF_RISCV_RVC: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElfError(pub String);

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ELF no válido: {}", self.0)
    }
}
impl std::error::Error for ElfError {}

fn fail<T>(msg: impl Into<String>) -> Result<T, ElfError> {
    Err(ElfError(msg.into()))
}

/// Lectura con límites comprobados.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn slice(&self, off: u32, len: u32) -> Result<&'a [u8], ElfError> {
        let (start, end) = (off as usize, off as usize + len as usize);
        match self.0.get(start..end) {
            Some(s) => Ok(s),
            None => fail(format!(
                "el fichero está truncado (se necesitan {end} bytes, hay {})",
                self.0.len()
            )),
        }
    }
    fn u16(&self, off: u32) -> Result<u16, ElfError> {
        let s = self.slice(off, 2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&self, off: u32) -> Result<u32, ElfError> {
        let s = self.slice(off, 4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

struct Section {
    kind: u32,
    flags: u32,
    addr: u32,
    off: u32,
    size: u32,
    link: u32,
    entsize: u32,
}

/// ¿Empieza el fichero con la firma ELF?
pub fn is_elf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x7fELF")
}

/// Carga un ejecutable.
pub fn load(bytes: &[u8]) -> Result<Program, ElfError> {
    let r = Reader(bytes);
    if !is_elf(bytes) {
        return fail("falta la firma 0x7F 'ELF'");
    }
    let ident = r.slice(0, 16)?;
    if ident[4] != 1 {
        return fail("es de 64 bits; compila con -march=rv32im -mabi=ilp32");
    }
    if ident[5] != 1 {
        return fail("no es little-endian");
    }
    let machine = r.u16(18)?;
    if machine != EM_RISCV {
        return fail(format!(
            "la arquitectura es {machine}, se esperaba RISC-V (243)"
        ));
    }
    match r.u16(16)? {
        2 => {}
        1 => return fail("es un objeto sin enlazar (.o); enlázalo primero"),
        3 => return fail("es dinámico o PIE; enlaza con -static -no-pie"),
        t => return fail(format!("tipo de fichero no ejecutable ({t})")),
    }
    if r.u32(36)? & EF_RISCV_RVC != 0 {
        return fail("usa instrucciones comprimidas; compila con -march=rv32im (sin «c»)");
    }
    let entry = r.u32(24)?;
    if entry % 4 != 0 {
        return fail(format!(
            "el punto de entrada 0x{entry:08x} no está alineado"
        ));
    }

    let (segments, init) = load_segments(&r)?;
    if !segments.iter().any(|s| s.executable && s.contains(entry)) {
        return fail(format!(
            "el punto de entrada 0x{entry:08x} no está en un segmento ejecutable"
        ));
    }

    // Las secciones son opcionales y solo aportan información: si están dañadas se ignoran.
    let sections = read_sections(&r).unwrap_or_default();
    let symbols = read_symbols(&r, &sections).unwrap_or_default();
    build(entry, segments, init, &sections, symbols)
}

type Image = (Vec<Segment>, Vec<(u32, Vec<u8>)>);

fn load_segments(r: &Reader) -> Result<Image, ElfError> {
    let (phoff, phentsize, phnum) = (r.u32(28)?, r.u16(42)? as u32, r.u16(44)? as u32);
    if phnum > 0 && phentsize < 32 {
        return fail("cabeceras de programa con tamaño incorrecto");
    }
    let mut segments: Vec<Segment> = Vec::new();
    let mut init = Vec::new();
    let mut total = 0u64;
    for i in 0..phnum {
        let Some(h) = phoff.checked_add(i * phentsize) else {
            return fail("tabla de cabeceras de programa fuera del fichero");
        };
        if r.u32(h)? != PT_LOAD {
            continue;
        }
        let at = |k: u32| r.u32(h.saturating_add(k));
        let (off, vaddr, filesz, memsz, flags) = (at(4)?, at(8)?, at(16)?, at(20)?, at(24)?);
        if memsz == 0 {
            continue;
        }
        if filesz > memsz {
            return fail("un segmento tiene más datos en fichero que en memoria");
        }
        if vaddr as u64 + memsz as u64 > 1 << 32 {
            return fail("un segmento se sale del espacio de 32 bits");
        }
        total += memsz as u64;
        if total > MAX_IMAGE {
            return fail(format!("ocupa más de {} MiB en memoria", MAX_IMAGE >> 20));
        }
        let executable = flags & 1 != 0;
        let seg = Segment {
            kind: if executable {
                SegmentKind::Text
            } else {
                SegmentKind::Data
            },
            base: vaddr,
            size: memsz,
            writable: flags & 2 != 0,
            executable,
        };
        if segments.len() == MAX_SEGMENTS {
            return fail(format!("tiene más de {MAX_SEGMENTS} segmentos cargables"));
        }
        if segments.iter().any(|s| overlaps(s, &seg)) {
            return fail("hay segmentos solapados");
        }
        init.push((vaddr, r.slice(off, filesz)?.to_vec()));
        segments.push(seg);
    }
    if segments.is_empty() {
        return fail("no contiene segmentos PT_LOAD");
    }
    Ok((segments, init))
}

fn overlaps(a: &Segment, b: &Segment) -> bool {
    (a.base as u64) < b.end() && (b.base as u64) < a.end()
}

fn read_sections(r: &Reader) -> Result<Vec<Section>, ElfError> {
    let (shoff, entsize, num) = (r.u32(32)?, r.u16(46)? as u32, r.u16(48)? as u32);
    if shoff == 0 || num == 0 {
        return Ok(Vec::new());
    }
    if entsize < 40 {
        return fail("cabeceras de sección con tamaño incorrecto");
    }
    (0..num)
        .map(|i| {
            let at = |k: u32| r.u32(shoff.saturating_add(i * entsize + k));
            Ok(Section {
                kind: at(4)?,
                flags: at(8)?,
                addr: at(12)?,
                off: at(16)?,
                size: at(20)?,
                link: at(24)?,
                entsize: at(36)?,
            })
        })
        .collect()
}

fn read_symbols(r: &Reader, sections: &[Section]) -> Result<BTreeMap<String, u32>, ElfError> {
    let mut out = BTreeMap::new();
    let Some(tab) = sections.iter().find(|s| s.kind == SHT_SYMTAB) else {
        return Ok(out);
    };
    let Some(strs) = sections.get(tab.link as usize) else {
        return Ok(out);
    };
    let names = r.slice(strs.off, strs.size)?;
    let table = Reader(r.slice(tab.off, tab.size)?);
    let step = tab.entsize.max(16);
    for i in 0..tab.size / step {
        if out.len() == MAX_SYMBOLS {
            break;
        }
        let base = i * step;
        let (name, value) = (table.u32(base)?, table.u32(base + 4)?);
        let info = table.slice(base + 12, 1)?[0];
        let shndx = table.u16(base + 14)?;
        // NOTYPE, OBJECT y FUNC definidos en alguna sección.
        if shndx == 0 || info & 0xF > 2 {
            continue;
        }
        let Some(rest) = names.get(name as usize..) else {
            continue;
        };
        let rest = &rest[..rest.len().min(MAX_NAME)];
        let len = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        let text = String::from_utf8_lossy(&rest[..len]);
        // `$x`/`$d` son marcas de mapeo del ensamblador, no nombres.
        if !text.is_empty() && !text.starts_with('$') {
            out.insert(text.into_owned(), value);
        }
    }
    Ok(out)
}

fn build(
    entry: u32,
    mut segments: Vec<Segment>,
    init: Vec<(u32, Vec<u8>)>,
    sections: &[Section],
    symbols: BTreeMap<String, u32>,
) -> Result<Program, ElfError> {
    let stack = Segment {
        kind: SegmentKind::Stack,
        base: STACK_TOP - STACK_SIZE,
        size: STACK_SIZE,
        writable: true,
        executable: false,
    };
    if segments.iter().any(|s| overlaps(s, &stack)) {
        return fail("un segmento ocupa la zona reservada para la pila (0x7ff00000-0x7fffffff)");
    }

    // Heap en la primera página libre tras los datos.
    let after_data = segments
        .iter()
        .filter(|s| s.base < stack.base)
        .map(Segment::end)
        .max()
        .or_else(|| segments.iter().map(Segment::end).max())
        .unwrap_or(0)
        .next_multiple_of(4096);
    let limit = if after_data <= stack.base as u64 {
        // El heap no debe tapar los periféricos que queden por encima.
        crate::soc::window_bases()
            .map(u64::from)
            .filter(|w| *w >= after_data)
            .fold(stack.base as u64, u64::min)
    } else {
        u32::MAX as u64
    };
    let heap_size = limit.saturating_sub(after_data).min(HEAP_SIZE as u64) as u32;
    let heap_start = after_data.min(u32::MAX as u64) as u32;

    let mut labels = SymbolMap::new();
    for (name, addr) in &symbols {
        let slot = labels.entry(*addr).or_insert_with(|| name.clone());
        if slot.starts_with('.') && !name.starts_with('.') {
            *slot = name.clone();
        }
    }

    // Con tabla de secciones se listan solo las de código; sin ella, los segmentos enteros.
    let mut ranges: Vec<(u32, u32)> = sections
        .iter()
        .filter(|s| s.flags & SHF_EXECINSTR != 0 && s.size > 0 && s.addr % 4 == 0)
        .map(|s| (s.addr, s.size))
        .collect();
    if ranges.is_empty() {
        ranges = segments
            .iter()
            .zip(&init)
            .filter(|(s, _)| s.executable)
            .map(|(_, (base, bytes))| (*base, bytes.len() as u32))
            .collect();
    }
    ranges.sort_unstable();
    let word_at = |pc: u32| {
        init.iter().find_map(|(base, bytes)| {
            let off = pc.checked_sub(*base)? as usize;
            let w = bytes.get(off..off + 4)?;
            Some(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
        })
    };
    let listing = ranges
        .iter()
        .flat_map(|&(base, size)| (0..size / 4).map(move |k| base.wrapping_add(k * 4)))
        .take(MAX_LISTING)
        .filter_map(|pc| {
            let raw = word_at(pc)?;
            Some(ListingEntry {
                pc,
                raw,
                disasm: disassemble_at(raw, pc, &labels),
                line: None,
                source: None,
                label: labels.get(&pc).cloned(),
            })
        })
        .collect();

    if heap_size > 0 {
        segments.push(Segment {
            kind: SegmentKind::Heap,
            base: heap_start,
            size: heap_size,
            writable: true,
            executable: false,
        });
    }
    segments.push(stack);

    let mut initial_regs = vec![(2, INITIAL_SP)];
    if let Some(gp) = symbols.get("__global_pointer$") {
        initial_regs.push((3, *gp));
    }
    Ok(Program {
        kind: ProgramKind::Elf,
        entry,
        segments,
        init,
        text_end: None,
        heap_start,
        initial_regs,
        listing,
        symbols,
    })
}
