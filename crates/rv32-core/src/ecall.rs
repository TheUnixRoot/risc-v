//! Llamadas al sistema compatibles con RARS/Venus.

use crate::cache::MemorySystem;
use crate::machine::Trap;
use crate::memory::AccessKind;

/// Tamaño máximo de salida que se conserva.
pub const CONSOLE_LIMIT: usize = 256 * 1024;
/// Longitud máxima de una cadena impresa con `a7=4`.
const STRING_LIMIT: u32 = 64 * 1024;

/// Salida acumulada del programa.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Console {
    bytes: Vec<u8>,
    truncated: bool,
    requested: u64,
}

impl Console {
    pub fn push(&mut self, data: &[u8]) {
        let room = CONSOLE_LIMIT - self.bytes.len();
        self.truncated |= data.len() > room;
        self.requested += data.len() as u64;
        self.bytes.extend_from_slice(&data[..data.len().min(room)]);
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Bytes que el programa ha querido imprimir, incluidos los descartados.
    pub fn requested(&self) -> u64 {
        self.requested
    }
    /// Se descartó salida por superar [`CONSOLE_LIMIT`].
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

/// Resultado de un servicio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Continúa; `Some` si el servicio devuelve un valor en `a0`.
    Continue(Option<u32>),
    Exit(i32),
}

/// Zona del heap gestionada por `sbrk`.
#[derive(Clone, Copy, Debug)]
pub struct Heap {
    pub start: u32,
    pub brk: u32,
    pub end: u32,
}

/// Atiende el servicio indicado en `a7`.
pub fn handle(
    regs: &[u32; 32],
    sys: &MemorySystem,
    console: &mut Console,
    heap: &mut Heap,
) -> Result<Outcome, Trap> {
    let (a0, a1, a2, a7) = (regs[10], regs[11], regs[12], regs[17]);
    let mut print = |s: String| {
        console.push(s.as_bytes());
        Ok(Outcome::Continue(None))
    };
    match a7 {
        1 => print((a0 as i32).to_string()),
        4 => {
            let mut text = Vec::new();
            for i in 0..STRING_LIMIT {
                let addr = a0.wrapping_add(i);
                sys.ram
                    .check(addr, 1, AccessKind::Load)
                    .map_err(Trap::Memory)?;
                match sys.peek(addr, 1) as u8 {
                    0 => break,
                    b => text.push(b),
                }
            }
            console.push(&text);
            Ok(Outcome::Continue(None))
        }
        9 => {
            let old = heap.brk;
            let new = old as i64 + a0 as i32 as i64;
            if new < heap.start as i64 || new > heap.end as i64 {
                return Ok(Outcome::Continue(Some(u32::MAX)));
            }
            heap.brk = new as u32;
            Ok(Outcome::Continue(Some(old)))
        }
        10 => Ok(Outcome::Exit(0)),
        11 => {
            console.push(&[a0 as u8]);
            Ok(Outcome::Continue(None))
        }
        17 | 93 => Ok(Outcome::Exit(a0 as i32)),
        34 => print(format!("0x{a0:08x}")),
        35 => print(format!("{a0:032b}")),
        36 => print(a0.to_string()),
        // write(fd, buf, len) de Linux, útil para ELF compilados con gcc/clang.
        64 if a0 == 1 || a0 == 2 => {
            let len = a2.min(STRING_LIMIT);
            let mut buf = Vec::with_capacity(len as usize);
            for i in 0..len {
                let addr = a1.wrapping_add(i);
                sys.ram
                    .check(addr, 1, AccessKind::Load)
                    .map_err(Trap::Memory)?;
                buf.push(sys.peek(addr, 1) as u8);
            }
            console.push(&buf);
            Ok(Outcome::Continue(Some(len)))
        }
        _ => Err(Trap::UnknownEcall { code: a7 }),
    }
}
