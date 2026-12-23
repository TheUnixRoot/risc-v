//! Configuración del hardware simulado.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Una instrucción por tick.
    Single,
    /// Pipeline clásico de 5 etapas.
    Pipeline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PredictorKind {
    AlwaysNotTaken,
    /// BHT de 1 bit consultada en ID.
    OneBit,
    /// BHT de contadores saturantes de 2 bits consultada en ID.
    TwoBitSaturating,
    /// BTB con contadores de 2 bits consultado en IF.
    BtbTwoBit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Replacement {
    Lru,
    Fifo,
    Random,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    WriteThrough,
    WriteBack,
}

/// Parámetros de una caché L1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    pub enabled: bool,
    /// Número de conjuntos (potencia de 2). Con 1 conjunto es totalmente asociativa.
    pub num_sets: u32,
    /// Vías por conjunto. Con 1 vía es de correspondencia directa.
    pub ways: u32,
    pub line_size_bytes: u32,
    pub replacement: Replacement,
    pub write_policy: WritePolicy,
    /// Traer la línea a la caché al fallar una escritura.
    pub write_allocate: bool,
    /// Ciclos extra por cada línea transferida (relleno o desalojo de línea sucia).
    pub miss_penalty_cycles: u32,
}

impl Default for CacheConfig {
    fn default() -> Self {
        CacheConfig {
            enabled: false,
            num_sets: 16,
            ways: 2,
            line_size_bytes: 16,
            replacement: Replacement::Lru,
            write_policy: WritePolicy::WriteBack,
            write_allocate: true,
            miss_penalty_cycles: 10,
        }
    }
}

impl CacheConfig {
    pub const MAX_LINES: u32 = 1024;
    pub const MAX_BYTES: u32 = 64 * 1024;

    pub fn validate(&self) -> Result<(), String> {
        penalty("miss_penalty_cycles", self.miss_penalty_cycles)?;
        self.validate_geometry(Self::MAX_LINES, Self::MAX_BYTES)
    }

    fn validate_geometry(&self, max_lines: u32, max_bytes: u32) -> Result<(), String> {
        let pow2 = |v: u32, name: &str, lo: u32, hi: u32| {
            if v.is_power_of_two() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(format!(
                    "{name} debe ser una potencia de 2 entre {lo} y {hi} (recibido {v})"
                ))
            }
        };
        pow2(self.num_sets, "num_sets", 1, max_lines)?;
        pow2(self.line_size_bytes, "line_size_bytes", 4, 256)?;
        if !(1..=64).contains(&self.ways) {
            return Err(format!(
                "ways debe estar entre 1 y 64 (recibido {})",
                self.ways
            ));
        }
        let lines = self.num_sets * self.ways;
        if lines > max_lines {
            return Err(format!(
                "la caché tendría {lines} líneas; el máximo es {max_lines}"
            ));
        }
        let bytes = lines * self.line_size_bytes;
        if bytes > max_bytes {
            return Err(format!(
                "la caché ocuparía {bytes} bytes; el máximo es {max_bytes}"
            ));
        }
        Ok(())
    }
}

fn penalty(name: &str, v: u32) -> Result<(), String> {
    if v > 1000 {
        return Err(format!("{name} no puede superar 1000 (recibido {v})"));
    }
    Ok(())
}

/// Caché L2 unificada, compartida por L1I y L1D.
///
/// Con *write-back* trae la línea al fallar una escritura; con *write-through*, no.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct L2Config {
    pub enabled: bool,
    pub num_sets: u32,
    pub ways: u32,
    pub line_size_bytes: u32,
    pub replacement: Replacement,
    pub write_policy: WritePolicy,
    /// Ciclos de cada consulta a L2, acierte o no. Sustituye a la penalización de L1.
    pub hit_penalty_cycles: u32,
    /// Ciclos extra por cada línea transferida entre L2 y RAM.
    pub ram_miss_penalty_cycles: u32,
}

impl Default for L2Config {
    fn default() -> Self {
        L2Config {
            enabled: false,
            num_sets: 64,
            ways: 4,
            line_size_bytes: 32,
            replacement: Replacement::Lru,
            write_policy: WritePolicy::WriteBack,
            hit_penalty_cycles: 4,
            ram_miss_penalty_cycles: 30,
        }
    }
}

impl L2Config {
    pub const MAX_LINES: u32 = 2048;
    pub const MAX_BYTES: u32 = 128 * 1024;

    /// La misma caché descrita con los parámetros comunes a todos los niveles.
    pub(crate) fn as_cache(&self) -> CacheConfig {
        CacheConfig {
            enabled: self.enabled,
            num_sets: self.num_sets,
            ways: self.ways,
            line_size_bytes: self.line_size_bytes,
            replacement: self.replacement,
            write_policy: self.write_policy,
            write_allocate: self.write_policy == WritePolicy::WriteBack,
            miss_penalty_cycles: self.ram_miss_penalty_cycles,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        penalty("hit_penalty_cycles", self.hit_penalty_cycles)?;
        penalty("ram_miss_penalty_cycles", self.ram_miss_penalty_cycles)?;
        self.as_cache()
            .validate_geometry(Self::MAX_LINES, Self::MAX_BYTES)
    }
}

/// Configuración completa del simulador.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimConfig {
    pub mode: Mode,
    pub forwarding: bool,
    pub branch_predictor: PredictorKind,
    pub l1i: CacheConfig,
    pub l1d: CacheConfig,
    /// Los clientes de la v1 no la envían: por defecto, desactivada.
    #[serde(default)]
    pub l2: L2Config,
    /// Permitir cargas y almacenamientos no alineados en lugar de generar una excepción.
    pub allow_misaligned: bool,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            mode: Mode::Pipeline,
            forwarding: true,
            branch_predictor: PredictorKind::AlwaysNotTaken,
            l1i: CacheConfig::default(),
            l1d: CacheConfig::default(),
            l2: L2Config::default(),
            allow_misaligned: false,
        }
    }
}

impl SimConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.l1i.validate().map_err(|e| format!("L1I: {e}"))?;
        self.l1d.validate().map_err(|e| format!("L1D: {e}"))?;
        self.l2.validate().map_err(|e| format!("L2: {e}"))
    }
}
