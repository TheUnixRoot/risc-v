//! Memoria principal segmentada (Text, Data, Heap, Stack), dispersa y paginada.
//!
//! Las páginas se comparten con `Arc` (copia en escritura), de modo que clonar la memoria
//! para un punto de control del historial cuesta poco.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

const PAGE_BITS: u32 = 12;
const PAGE_SIZE: usize = 1 << PAGE_BITS;
type Page = [u8; PAGE_SIZE];

/// Dirección base de `.text` para programas ensamblados.
pub const TEXT_BASE: u32 = 0x0040_0000;
/// Dirección base de `.data`.
pub const DATA_BASE: u32 = 0x1000_0000;
/// Primera dirección por encima de la pila.
pub const STACK_TOP: u32 = 0x8000_0000;
/// Tamaño de la pila.
pub const STACK_SIZE: u32 = 1 << 20;
/// Tamaño del heap.
pub const HEAP_SIZE: u32 = 4 << 20;
/// Límite de `.text`.
pub const TEXT_MAX: u32 = 256 << 10;
/// Límite de `.data` + `.rodata` + `.bss`.
pub const DATA_MAX: u32 = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentKind {
    Text,
    Data,
    Heap,
    Stack,
}

/// Región mapeada `[base, base + size)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Segment {
    pub kind: SegmentKind,
    pub base: u32,
    pub size: u32,
    pub writable: bool,
    pub executable: bool,
}

impl Segment {
    pub fn contains(&self, addr: u32) -> bool {
        addr >= self.base && addr - self.base < self.size
    }
    /// Fin exclusivo, en 64 bits para no desbordar en lo alto del espacio.
    pub fn end(&self) -> u64 {
        self.base as u64 + self.size as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessKind {
    Fetch,
    Load,
    Store,
}

/// Acceso a memoria inválido.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "fault", rename_all = "lowercase")]
pub enum MemFault {
    Misaligned {
        addr: u32,
        width: u32,
        access: AccessKind,
    },
    Unmapped {
        addr: u32,
        width: u32,
        access: AccessKind,
    },
    Protection {
        addr: u32,
        width: u32,
        access: AccessKind,
    },
}

impl fmt::Display for MemFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = |a: &AccessKind| match a {
            AccessKind::Fetch => "búsqueda de instrucción",
            AccessKind::Load => "lectura",
            AccessKind::Store => "escritura",
        };
        match self {
            MemFault::Misaligned {
                addr,
                width,
                access,
            } => write!(
                f,
                "{} de {width} bytes no alineada en 0x{addr:08x}",
                verb(access)
            ),
            MemFault::Unmapped { addr, access, .. } => {
                write!(
                    f,
                    "{} en una dirección no mapeada: 0x{addr:08x}",
                    verb(access)
                )
            }
            MemFault::Protection { addr, access, .. } => {
                write!(
                    f,
                    "{} no permitida en el segmento de 0x{addr:08x}",
                    verb(access)
                )
            }
        }
    }
}

/// Memoria principal.
#[derive(Clone)]
pub struct Memory {
    segments: Arc<[Segment]>,
    pages: BTreeMap<u32, Arc<Page>>,
    allow_misaligned: bool,
}

impl Memory {
    pub fn new(segments: Vec<Segment>, allow_misaligned: bool) -> Self {
        Memory {
            segments: segments.into(),
            pages: BTreeMap::new(),
            allow_misaligned,
        }
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn segment_at(&self, addr: u32) -> Option<&Segment> {
        self.segments.iter().find(|s| s.contains(addr))
    }

    /// Comprueba alineación, mapeo y permisos de un acceso.
    pub fn check(&self, addr: u32, width: u32, access: AccessKind) -> Result<(), MemFault> {
        if addr % width != 0 && (!self.allow_misaligned || access == AccessKind::Fetch) {
            return Err(MemFault::Misaligned {
                addr,
                width,
                access,
            });
        }
        let unmapped = MemFault::Unmapped {
            addr,
            width,
            access,
        };
        let allows = |seg: &Segment| match access {
            AccessKind::Fetch => seg.executable,
            AccessKind::Load => true,
            AccessKind::Store => seg.writable,
        };
        let seg = self.segment_at(addr).ok_or(unmapped)?;
        let end = addr as u64 + width as u64;
        let mut allowed = allows(seg);
        if end > seg.end() {
            // No alineado y a caballo entre dos segmentos contiguos: han de permitirlo los dos.
            let rest = u32::try_from(seg.end()).ok();
            let next = rest.and_then(|a| self.segment_at(a)).ok_or(unmapped)?;
            if end > next.end() {
                return Err(unmapped);
            }
            allowed &= allows(next);
        }
        if allowed {
            Ok(())
        } else {
            Err(MemFault::Protection {
                addr,
                width,
                access,
            })
        }
    }

    /// Lee bytes sin comprobar permisos; lo nunca escrito vale 0.
    pub fn read_bytes(&self, addr: u32, out: &mut [u8]) {
        let mut done = 0;
        while done < out.len() {
            let a = addr.wrapping_add(done as u32);
            let off = a as usize & (PAGE_SIZE - 1);
            let n = (PAGE_SIZE - off).min(out.len() - done);
            let dst = &mut out[done..done + n];
            match self.pages.get(&(a >> PAGE_BITS)) {
                Some(p) => dst.copy_from_slice(&p[off..off + n]),
                None => dst.fill(0),
            }
            done += n;
        }
    }

    /// Escribe bytes sin comprobar permisos (carga de programas y desalojos de caché).
    pub fn write_bytes(&mut self, addr: u32, data: &[u8]) {
        let mut done = 0;
        while done < data.len() {
            let a = addr.wrapping_add(done as u32);
            let off = a as usize & (PAGE_SIZE - 1);
            let n = (PAGE_SIZE - off).min(data.len() - done);
            let page = self
                .pages
                .entry(a >> PAGE_BITS)
                .or_insert_with(|| Arc::new([0; PAGE_SIZE]));
            Arc::make_mut(page)[off..off + n].copy_from_slice(&data[done..done + n]);
            done += n;
        }
    }

    pub fn read_u32(&self, addr: u32) -> u32 {
        let mut b = [0; 4];
        self.read_bytes(addr, &mut b);
        u32::from_le_bytes(b)
    }

    /// Contenido no nulo como lista `(dirección de página, bytes)`, para comparar estados.
    pub fn nonzero_pages(&self) -> Vec<(u32, Vec<u8>)> {
        self.pages
            .iter()
            .filter(|(_, p)| p.iter().any(|b| *b != 0))
            .map(|(n, p)| (n << PAGE_BITS, p.to_vec()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(allow: bool) -> Memory {
        Memory::new(
            vec![
                Segment {
                    kind: SegmentKind::Text,
                    base: 0x1000,
                    size: 0x100,
                    writable: false,
                    executable: true,
                },
                Segment {
                    kind: SegmentKind::Stack,
                    base: 0xFFFF_F000,
                    size: 0x1000,
                    writable: true,
                    executable: false,
                },
            ],
            allow,
        )
    }

    #[test]
    fn little_endian_and_page_crossing() {
        let mut m = mem(true);
        m.write_bytes(0x1FFE, &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(m.read_u32(0x1FFE), 0x4433_2211);
        assert_eq!(m.read_u32(0x2000), 0x0000_4433);
    }

    #[test]
    fn permissions_alignment_and_bounds() {
        let m = mem(false);
        assert!(m.check(0x1000, 4, AccessKind::Fetch).is_ok());
        assert!(matches!(
            m.check(0x1000, 4, AccessKind::Store),
            Err(MemFault::Protection { .. })
        ));
        assert!(matches!(
            m.check(0xFFFF_F000, 4, AccessKind::Fetch),
            Err(MemFault::Protection { .. })
        ));
        assert!(matches!(
            m.check(0x1002, 4, AccessKind::Load),
            Err(MemFault::Misaligned { .. })
        ));
        assert!(matches!(
            m.check(0x1100, 1, AccessKind::Load),
            Err(MemFault::Unmapped { .. })
        ));
        // Último byte del espacio de direcciones: sin desbordamiento.
        assert!(m.check(0xFFFF_FFFC, 4, AccessKind::Store).is_ok());
        let m = mem(true);
        assert!(m.check(0x1001, 4, AccessKind::Load).is_ok());
        assert!(matches!(
            m.check(0x10FE, 4, AccessKind::Load),
            Err(MemFault::Unmapped { .. })
        ));
        assert!(matches!(
            m.check(0xFFFF_FFFE, 4, AccessKind::Load),
            Err(MemFault::Unmapped { .. })
        ));
    }

    #[test]
    fn clones_are_independent() {
        let mut a = mem(false);
        a.write_bytes(0xFFFF_F000, &[1]);
        let b = a.clone();
        a.write_bytes(0xFFFF_F000, &[2]);
        assert_eq!(b.read_u32(0xFFFF_F000), 1);
        assert_eq!(a.read_u32(0xFFFF_F000), 2);
    }
}
