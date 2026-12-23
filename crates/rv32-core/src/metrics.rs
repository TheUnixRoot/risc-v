//! Métricas de rendimiento.

use serde::Serialize;

/// Causa de que una burbuja ocupe el lugar de una instrucción.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleCause {
    /// Llenado inicial del pipeline.
    Startup,
    /// Parada por un riesgo de datos.
    Data,
    /// Instrucciones anuladas por un salto.
    Control,
    /// Fallo de L1I.
    CacheI,
    /// Fallo de L1D.
    CacheD,
    /// Vaciado al entrar en un manejador de excepción o interrupción, o al volver con `MRET`.
    Trap,
    /// Espera de una interrupción en `WFI`.
    Idle,
}

/// Ciclos perdidos según la causa de la burbuja que llega a WB.
///
/// En el pipeline se cumple exactamente `cycles = instructions_retired + total()`
/// (más uno si el programa acaba en una excepción o al agotarse el código, porque esa última
/// posición ni se retira ni es una burbuja).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CpiStack {
    pub startup: u64,
    pub data: u64,
    pub control: u64,
    pub cache_i: u64,
    pub cache_d: u64,
    pub trap: u64,
    pub idle: u64,
}

impl CpiStack {
    pub fn add(&mut self, cause: BubbleCause) {
        *match cause {
            BubbleCause::Startup => &mut self.startup,
            BubbleCause::Data => &mut self.data,
            BubbleCause::Control => &mut self.control,
            BubbleCause::CacheI => &mut self.cache_i,
            BubbleCause::CacheD => &mut self.cache_d,
            BubbleCause::Trap => &mut self.trap,
            BubbleCause::Idle => &mut self.idle,
        } += 1;
    }
    pub fn total(&self) -> u64 {
        self.startup
            + self.data
            + self.control
            + self.cache_i
            + self.cache_d
            + self.trap
            + self.idle
    }
}

/// Contadores acumulados desde el reinicio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Metrics {
    pub cycles: u64,
    pub instructions_retired: u64,
    pub cpi: Option<f64>,
    pub ipc: Option<f64>,
    /// Instrucciones que dependen (RAW) de otra que aún está en EX o MEM.
    pub data_hazards: u64,
    /// Veces que un salto obligó a redirigir la búsqueda.
    pub control_hazards: u64,
    /// Ciclos que ID pasó parada por un riesgo de datos.
    pub data_stalls: u64,
    /// De ellos, los causados por una carga inmediatamente anterior en EX.
    pub load_use_stalls: u64,
    /// `icache_stalls + dcache_stalls`.
    pub cache_stalls: u64,
    pub icache_stalls: u64,
    pub dcache_stalls: u64,
    /// Instrucciones anuladas.
    pub flushes: u64,
    /// Saltos condicionales resueltos.
    pub branch_total: u64,
    pub branch_mispredictions: u64,
    pub branch_accuracy: Option<f64>,
    /// Operandos obtenidos por adelantamiento.
    pub forwarding_events: u64,
    pub cpi_stack: CpiStack,
    /// Excepciones e interrupciones atendidas por el manejador del programa.
    pub traps_taken: u64,
}

impl Metrics {
    /// Completa los campos derivados.
    pub fn finish(mut self) -> Self {
        let ratio = |a: u64, b: u64| (b > 0).then(|| a as f64 / b as f64);
        self.cpi = ratio(self.cycles, self.instructions_retired);
        self.ipc = ratio(self.instructions_retired, self.cycles);
        self.cache_stalls = self.icache_stalls + self.dcache_stalls;
        self.branch_accuracy = ratio(
            self.branch_total - self.branch_mispredictions,
            self.branch_total,
        );
        self
    }
}
