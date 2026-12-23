//! Sesiones en memoria: un simulador independiente por cliente.

use rv32_core::assembler::assemble;
use rv32_core::config::SimConfig;
use rv32_core::examples;
use rv32_core::program::Program;
use rv32_core::simulator::Simulator;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// El cerrojo de cada sesión es asíncrono: las peticiones que esperan turno no ocupan hilos y
/// una sesión saturada no deja sin servicio a las demás.
pub type Shared = Arc<tokio::sync::Mutex<Session>>;

/// Sesiones simultáneas como máximo; al superarlo se descarta la más inactiva.
pub const MAX_SESSIONS: usize = 64;
/// Una sesión sin uso durante este tiempo se elimina.
const IDLE_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
/// Sesión que comparten los clientes que no envían `X-Session-Id` (por ejemplo, `curl`).
pub const DEFAULT_SESSION: &str = "default";

pub struct Session {
    pub sim: Simulator,
    /// Identifica el programa cargado: cambia en cada carga.
    pub program_id: u64,
    pub name: String,
}

/// Identificador para un programa recién cargado. No se repite entre arranques del servidor:
/// así una página abierta desde antes nota que su sesión ya no existe.
fn next_program_id() -> u64 {
    static NEXT: OnceLock<AtomicU64> = OnceLock::new();
    NEXT.get_or_init(|| {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        // Milisegundos × 1000: por debajo de 2^53, que JavaScript representa sin redondeo.
        AtomicU64::new(now.map_or(0, |d| d.as_millis() as u64) * 1000 + 1)
    })
    .fetch_add(1, Ordering::Relaxed)
}

impl Session {
    fn new() -> Result<Self, String> {
        let example = examples::all()
            .into_iter()
            .next()
            .ok_or("no hay ejemplos incrustados")?;
        let program = assemble(example.source).map_err(|e| {
            let first = e.first().map(ToString::to_string).unwrap_or_default();
            format!("el ejemplo inicial no ensambla: {first}")
        })?;
        Ok(Session {
            sim: Simulator::new(program, SimConfig::default())?,
            program_id: next_program_id(),
            name: example.id.to_owned(),
        })
    }

    /// Carga otro programa conservando la configuración del hardware.
    pub fn load(&mut self, name: String, program: Program, cfg: SimConfig) -> Result<(), String> {
        let mut sim = Simulator::new(program, cfg)?;
        // Los mandos son físicos: cambiar de programa no los mueve.
        let soc = &self.sim.arch().sys.soc;
        let (switches, buttons) = (soc.switches(), soc.buttons());
        sim.with_soc(|soc| {
            soc.set_switches(switches);
            soc.set_buttons(buttons);
        });
        self.sim = sim;
        self.program_id = next_program_id();
        self.name = name;
        Ok(())
    }
}

struct Entry {
    session: Shared,
    last_used: Instant,
}

/// Almacén de sesiones.
#[derive(Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, Entry>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sessions {
    /// Obtiene la sesión, creándola si no existe.
    pub fn get(&self, id: &str) -> Result<Shared, String> {
        let now = Instant::now();
        let mut map = lock(&self.map);
        if let Some(e) = map.get_mut(id) {
            e.last_used = now;
            return Ok(e.session.clone());
        }
        map.retain(|_, e| now.duration_since(e.last_used) < IDLE_LIMIT);
        while map.len() >= MAX_SESSIONS {
            let oldest = map
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => map.remove(&k),
                None => break,
            };
        }
        let session = Arc::new(tokio::sync::Mutex::new(Session::new()?));
        map.insert(
            id.to_owned(),
            Entry {
                session: session.clone(),
                last_used: now,
            },
        );
        Ok(session)
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Un identificador válido tiene de 8 a 64 caracteres alfanuméricos o guiones.
pub fn valid_id(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
