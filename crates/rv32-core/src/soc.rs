//! Bus de periféricos del SoC (MMIO).
//!
//! Cada periférico ocupa una ventana de 64 KiB. Los accesos nunca pasan por las cachés, tardan
//! un ciclo y producen sus efectos en la etapa MEM.
//!
//! | Ventana       | Periférico                                  |
//! |---------------|---------------------------------------------|
//! | `0x0200_0000` | CLINT: temporizador de máquina              |
//! | `0x4000_0000` | Pantalla de 64×64 píxeles `0x00RRGGBB`      |
//! | `0x4001_0000` | Botones y teclado                           |
//! | `0x4002_0000` | UART                                        |
//! | `0x4003_0000` | LEDs, interruptores y display de 7 segmentos |
//! | `0x4004_0000` | Generador pseudoaleatorio                   |

use crate::memory::{AccessKind, MemFault, Segment};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Arc;

pub const MTIMECMP: u32 = 0x0200_4000;
pub const MTIME: u32 = 0x0200_BFF8;

pub const FB_BASE: u32 = 0x4000_0000;
pub const FB_WIDTH: u32 = 0x4000_4000;
pub const FB_HEIGHT: u32 = 0x4000_4004;
pub const FB_CLEAR: u32 = 0x4000_4008;
pub const FB_COMMIT: u32 = 0x4000_400C;
pub const FB_FRAME_COUNT: u32 = 0x4000_4010;

pub const INPUT_STATE: u32 = 0x4001_0000;
pub const INPUT_LAST_KEY: u32 = 0x4001_0004;

pub const UART_TX: u32 = 0x4002_0000;
pub const UART_RX: u32 = 0x4002_0004;
pub const UART_STATUS: u32 = 0x4002_0008;

pub const GPIO_LEDS: u32 = 0x4003_0000;
pub const GPIO_SWITCHES: u32 = 0x4003_0004;
pub const GPIO_SEVEN_SEG: u32 = 0x4003_0008;

pub const RNG_VALUE: u32 = 0x4004_0000;
pub const RNG_SEED: u32 = 0x4004_0004;

/// Lado de la pantalla, en píxeles.
pub const FB_SIDE: usize = 64;
pub const FB_PIXELS: usize = FB_SIDE * FB_SIDE;
/// Botones con función asignada en `INPUT_STATE`.
pub const BUTTON_MASK: u32 = 0x3F;
/// Pulsaciones pendientes como máximo; al superarlo se pierden las más antiguas.
pub const KEY_QUEUE: usize = 16;
/// Bytes que caben en la FIFO de recepción de la UART.
pub const UART_RX_FIFO: usize = 1024;
/// Salida de la UART que se conserva: los últimos bytes.
pub const UART_LOG: usize = 16 * 1024;
/// Semilla del generador al arrancar. Escribir 0 en `RNG_SEED` la restaura.
pub const RNG_DEFAULT_SEED: u32 = 0x2545_F491;

/// `MTIP`: interrupción de temporizador pendiente.
pub const MIP_TIMER: u32 = 1 << 7;
/// `MEIP`: interrupción externa pendiente.
pub const MIP_EXTERNAL: u32 = 1 << 11;

const WINDOW_BITS: u32 = 16;
/// Ventana de cada periférico, identificada por los 16 bits altos de la dirección.
const WINDOWS: [u32; 6] = [0x0200, 0x4000, 0x4001, 0x4002, 0x4003, 0x4004];

/// Dirección en la que empieza cada ventana de periférico.
pub fn window_bases() -> impl Iterator<Item = u32> {
    WINDOWS.iter().map(|w| w << WINDOW_BITS)
}

type Pixels = [u32; FB_PIXELS];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    ReadWrite,
    ReadOnly,
    /// Leerlo devuelve 0.
    WriteOnly,
}

/// Permisos de la palabra situada en `addr` (alineada a 4), si existe.
fn register(addr: u32) -> Option<Access> {
    use Access::*;
    Some(match addr {
        FB_BASE..FB_WIDTH => ReadWrite,
        FB_WIDTH | FB_HEIGHT | FB_FRAME_COUNT => ReadOnly,
        FB_CLEAR | FB_COMMIT | UART_TX | RNG_SEED => WriteOnly,
        INPUT_STATE | INPUT_LAST_KEY | UART_RX | UART_STATUS | GPIO_SWITCHES | RNG_VALUE => {
            ReadOnly
        }
        GPIO_LEDS | GPIO_SEVEN_SEG => ReadWrite,
        MTIME | 0x0200_BFFC | MTIMECMP | 0x0200_4004 => ReadWrite,
        _ => return None,
    })
}

fn xorshift32(mut x: u32) -> u32 {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x
}

/// Sustituye la mitad baja (`high = false`) o alta de un valor de 64 bits.
fn with_half(v: u64, high: bool, half: u32) -> u64 {
    if high {
        (v & 0xFFFF_FFFF) | ((half as u64) << 32)
    } else {
        (v & !0xFFFF_FFFF) | half as u64
    }
}

/// Estado de todos los periféricos.
///
/// Los búferes grandes van en `Arc` (copia en escritura): clonarlos para el historial es barato.
#[derive(Clone)]
pub struct Soc {
    /// Ventanas activas: una tapada por un segmento del programa deja de responder.
    enabled: [bool; WINDOWS.len()],
    /// Ciclos completados. Lo actualiza el motor en cada tick.
    pub now: u64,
    time_offset: u64,
    mtimecmp: u64,
    pixels: Arc<Pixels>,
    /// Último fotograma confirmado con `FB_COMMIT`.
    committed: Option<Arc<Pixels>>,
    frames: u32,
    buttons: u32,
    keys: VecDeque<u8>,
    tx: Arc<Vec<u8>>,
    tx_total: u64,
    rx: VecDeque<u8>,
    leds: u32,
    switches: u32,
    seven_seg: u32,
    rng: u32,
}

impl Soc {
    pub fn new(segments: &[Segment]) -> Self {
        let free = |w: u32| {
            let (lo, hi) = ((w as u64) << WINDOW_BITS, ((w + 1) as u64) << WINDOW_BITS);
            !segments
                .iter()
                .any(|s| (s.base as u64) < hi && lo < s.end())
        };
        Soc {
            enabled: WINDOWS.map(free),
            now: 0,
            time_offset: 0,
            mtimecmp: u64::MAX,
            pixels: Arc::new([0; FB_PIXELS]),
            committed: None,
            frames: 0,
            buttons: 0,
            keys: VecDeque::new(),
            tx: Arc::default(),
            tx_total: 0,
            rx: VecDeque::new(),
            leds: 0,
            switches: 0,
            seven_seg: 0,
            rng: RNG_DEFAULT_SEED,
        }
    }

    /// ¿Atiende algún periférico esta dirección?
    #[inline]
    pub fn claims(&self, addr: u32) -> bool {
        let window = addr >> WINDOW_BITS;
        match window {
            0x0200 => self.enabled[0],
            0x4000..=0x4004 => self.enabled[(window - 0x4000) as usize + 1],
            _ => false,
        }
    }

    /// Comprueba un acceso a una dirección de [`Soc::claims`]. La alineación es obligatoria
    /// aunque la configuración permita accesos a RAM no alineados.
    pub fn check(&self, addr: u32, width: u32, access: AccessKind) -> Result<(), MemFault> {
        if addr % width != 0 {
            return Err(MemFault::Misaligned {
                addr,
                width,
                access,
            });
        }
        match (register(addr & !3), access) {
            (None, _) => Err(MemFault::Unmapped {
                addr,
                width,
                access,
            }),
            (Some(Access::ReadOnly), AccessKind::Store) | (_, AccessKind::Fetch) => {
                Err(MemFault::Protection {
                    addr,
                    width,
                    access,
                })
            }
            _ => Ok(()),
        }
    }

    pub fn mtime(&self) -> u64 {
        self.now.wrapping_add(self.time_offset)
    }

    /// Interrupciones pendientes: lo que lee `mip`.
    pub fn pending_interrupts(&self) -> u32 {
        let timer = self.mtime() >= self.mtimecmp;
        let external = !self.rx.is_empty() || !self.keys.is_empty();
        (timer as u32 * MIP_TIMER) | (external as u32 * MIP_EXTERNAL)
    }

    /// Palabra en `addr` (alineada a 4), sin efectos secundarios.
    fn peek_word(&self, addr: u32) -> u32 {
        match addr {
            FB_BASE..FB_WIDTH => self.pixels[((addr - FB_BASE) / 4) as usize],
            FB_WIDTH | FB_HEIGHT => FB_SIDE as u32,
            FB_FRAME_COUNT => self.frames,
            INPUT_STATE => self.buttons,
            INPUT_LAST_KEY => self.keys.front().copied().unwrap_or(0) as u32,
            UART_RX => self.rx.front().copied().unwrap_or(0) as u32,
            UART_STATUS => 1 | ((!self.rx.is_empty() as u32) << 1),
            GPIO_LEDS => self.leds,
            GPIO_SWITCHES => self.switches,
            GPIO_SEVEN_SEG => self.seven_seg,
            RNG_VALUE => xorshift32(self.rng),
            MTIME => self.mtime() as u32,
            0x0200_BFFC => (self.mtime() >> 32) as u32,
            MTIMECMP => self.mtimecmp as u32,
            0x0200_4004 => (self.mtimecmp >> 32) as u32,
            _ => 0,
        }
    }

    /// Byte en `addr` sin efectos secundarios, para inspección.
    pub fn peek_byte(&self, addr: u32) -> u8 {
        (self.peek_word(addr & !3) >> ((addr & 3) * 8)) as u8
    }

    /// Lectura del procesador, ya comprobada con [`Soc::check`].
    ///
    /// Las lecturas destructivas (`INPUT_LAST_KEY`, `UART_RX`, `RNG_VALUE`) solo consumen el dato
    /// si el acceso incluye el byte bajo del registro.
    pub fn read(&mut self, addr: u32, width: u32) -> u32 {
        let value = self.peek_word(addr & !3);
        match addr {
            INPUT_LAST_KEY => drop(self.keys.pop_front()),
            UART_RX => drop(self.rx.pop_front()),
            RNG_VALUE => self.rng = value,
            _ => {}
        }
        (value >> ((addr & 3) * 8)) & mask(width)
    }

    /// Escritura del procesador, ya comprobada con [`Soc::check`]. Las escrituras parciales
    /// conservan el resto del registro.
    pub fn write(&mut self, addr: u32, width: u32, value: u32) {
        let (word, shift) = (addr & !3, (addr & 3) * 8);
        let lane = mask(width) << shift;
        let v = (self.peek_word(word) & !lane) | ((value << shift) & lane);
        match word {
            FB_BASE..FB_WIDTH => {
                let i = ((word - FB_BASE) / 4) as usize;
                if self.pixels[i] != v {
                    Arc::make_mut(&mut self.pixels)[i] = v;
                }
            }
            FB_CLEAR => self.pixels = Arc::new([v; FB_PIXELS]),
            FB_COMMIT => {
                self.frames = self.frames.wrapping_add(1);
                self.committed = Some(self.pixels.clone());
            }
            UART_TX if shift == 0 => self.transmit(v as u8),
            GPIO_LEDS => self.leds = v & 0xFFFF,
            GPIO_SEVEN_SEG => self.seven_seg = v,
            RNG_SEED => self.rng = if v == 0 { RNG_DEFAULT_SEED } else { v },
            MTIME | 0x0200_BFFC => {
                let t = with_half(self.mtime(), word != MTIME, v);
                self.time_offset = t.wrapping_sub(self.now);
            }
            MTIMECMP | 0x0200_4004 => {
                self.mtimecmp = with_half(self.mtimecmp, word != MTIMECMP, v);
            }
            _ => {}
        }
    }

    fn transmit(&mut self, byte: u8) {
        let log = Arc::make_mut(&mut self.tx);
        // Se recorta de golpe para que el coste por byte sea constante.
        if log.len() >= UART_LOG {
            log.drain(..UART_LOG / 2);
        }
        log.push(byte);
        self.tx_total += 1;
    }

    // --- Mundo exterior -----------------------------------------------------

    /// Botones pulsados en este momento.
    pub fn set_buttons(&mut self, state: u32) {
        self.buttons = state & BUTTON_MASK;
    }
    /// Encola una pulsación para `INPUT_LAST_KEY`. El 0 significa «cola vacía» y se ignora.
    pub fn push_key(&mut self, key: u8) {
        if key == 0 {
            return;
        }
        if self.keys.len() == KEY_QUEUE {
            self.keys.pop_front();
        }
        self.keys.push_back(key);
    }
    /// Entrega bytes a la UART. Devuelve cuántos han cabido.
    pub fn uart_receive(&mut self, bytes: &[u8]) -> usize {
        let n = bytes.len().min(UART_RX_FIFO - self.rx.len());
        self.rx.extend(&bytes[..n]);
        n
    }
    pub fn set_switches(&mut self, state: u8) {
        self.switches = state as u32;
    }

    pub fn buttons(&self) -> u32 {
        self.buttons
    }
    pub fn switches(&self) -> u8 {
        self.switches as u8
    }
    pub fn leds(&self) -> u32 {
        self.leds
    }
    pub fn seven_seg(&self) -> u32 {
        self.seven_seg
    }
    /// Fotogramas confirmados.
    pub fn frames(&self) -> u32 {
        self.frames
    }
    /// Últimos bytes enviados por la UART.
    pub fn uart_log(&self) -> &[u8] {
        &self.tx
    }

    /// Píxeles que se están dibujando, confirmados o no.
    pub fn live_pixels(&self) -> &[u32] {
        self.pixels.as_slice()
    }
    /// Lo que muestra la pantalla: el último fotograma confirmado o, si el programa no usa
    /// `FB_COMMIT`, el contenido en directo.
    pub fn screen(&self) -> &[u32] {
        self.committed.as_ref().unwrap_or(&self.pixels).as_slice()
    }

    pub fn view(&self) -> SocView {
        SocView {
            leds: self.leds,
            switches: self.switches,
            seven_seg: self.seven_seg,
            buttons: self.buttons,
            keys_pending: self.keys.len(),
            uart_tx_log: String::from_utf8_lossy(&self.tx).into_owned(),
            uart_tx_total: self.tx_total,
            uart_rx_pending: self.rx.len(),
            frame_id: self.frames,
            rng_state: self.rng,
            clint: ClintView {
                mtime: format!("0x{:016x}", self.mtime()),
                mtimecmp: format!("0x{:016x}", self.mtimecmp),
                timer_pending: self.pending_interrupts() & MIP_TIMER != 0,
            },
        }
    }
}

fn mask(width: u32) -> u32 {
    match width {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => u32::MAX,
    }
}

/// Temporizador de máquina. Los valores van en hexadecimal: un número JSON pierde precisión
/// por encima de 2^53.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClintView {
    pub mtime: String,
    pub mtimecmp: String,
    pub timer_pending: bool,
}

/// Estado serializable de los periféricos (sin los píxeles).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SocView {
    pub leds: u32,
    pub switches: u32,
    pub seven_seg: u32,
    pub buttons: u32,
    pub keys_pending: usize,
    pub uart_tx_log: String,
    /// Bytes enviados desde el reinicio, incluidos los que ya no están en el registro.
    pub uart_tx_total: u64,
    pub uart_rx_pending: usize,
    pub frame_id: u32,
    pub rng_state: u32,
    pub clint: ClintView,
}
