//! Catálogo de programas didácticos incrustados en el binario.

use crate::config::{CacheConfig, PredictorKind, SimConfig};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Example {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    /// Hardware con el que el ejemplo se aprecia mejor.
    pub recommended: SimConfig,
    /// Usa la pantalla y los periféricos, y no termina nunca.
    pub soc: bool,
}

/// Todos los ejemplos, en orden didáctico.
pub fn all() -> Vec<Example> {
    let base = SimConfig::default;
    let predictor = |branch_predictor| SimConfig {
        branch_predictor,
        ..base()
    };
    let l1d = SimConfig {
        l1d: CacheConfig {
            enabled: true,
            ..Default::default()
        },
        ..base()
    };
    vec![
        Example {
            id: "01_fibonacci",
            title: "Fibonacci iterativo",
            description: "Bucles, saltos y ecall. El mejor punto de partida.",
            source: include_str!("../examples_asm/01_fibonacci.s"),
            recommended: base(),
            soc: false,
        },
        Example {
            id: "02_hazards_forwarding",
            title: "Riesgos y forwarding",
            description: "RAW, load-use y diferencia de CPI con forwarding ON y OFF.",
            source: include_str!("../examples_asm/02_hazards_forwarding.s"),
            recommended: base(),
            soc: false,
        },
        Example {
            id: "03_branch_prediction",
            title: "Predicción de saltos",
            description: "Patrón predecible frente a alternante: fallos y flushes en el Gantt.",
            source: include_str!("../examples_asm/03_branch_prediction.s"),
            recommended: predictor(PredictorKind::TwoBitSaturating),
            soc: false,
        },
        Example {
            id: "04_cache_row_vs_col",
            title: "Caché: filas y columnas",
            description: "La misma matriz recorrida por filas y por columnas con L1D activa.",
            source: include_str!("../examples_asm/04_cache_row_vs_col.s"),
            recommended: l1d.clone(),
            soc: false,
        },
        Example {
            id: "05_quicksort_recursive",
            title: "Quicksort recursivo",
            description: "Recursión real con marcos de pila: sp, ra y s0-s2.",
            source: include_str!("../examples_asm/05_quicksort_recursive.s"),
            recommended: l1d,
            soc: false,
        },
        Example {
            id: "06_ternary_gemv",
            title: "Matriz-vector ternaria",
            description: "Pesos -1/0/+1 sin multiplicar (RV32I) frente a MUL (RV32M).",
            source: include_str!("../examples_asm/06_ternary_gemv.s"),
            recommended: predictor(PredictorKind::BtbTwoBit),
            soc: false,
        },
        Example {
            id: "07_game_of_life_64x64",
            title: "Juego de la vida (64×64)",
            description: "Conway en la pantalla: cañón de Gosper, púlsar y ruido del PRNG.",
            source: include_str!("../examples_asm/07_game_of_life_64x64.s"),
            recommended: predictor(PredictorKind::BtbTwoBit),
            soc: true,
        },
        Example {
            id: "08_snake_64x64",
            title: "Snake (64×64)",
            description: "Juego completo: WASD, flechas o cruceta; ENTER o ESPACIO reinician.",
            source: include_str!("../examples_asm/08_snake_64x64.s"),
            recommended: predictor(PredictorKind::BtbTwoBit),
            soc: true,
        },
        Example {
            id: "09_timer_irq_soc",
            title: "Interrupciones de temporizador",
            description: "CLINT, mtvec y mret: LEDs y barras por interrupción, fondo con SW0-SW7.",
            source: include_str!("../examples_asm/09_timer_irq_soc.s"),
            recommended: predictor(PredictorKind::BtbTwoBit),
            soc: true,
        },
        Example {
            id: "10_uart_console_soc",
            title: "Consola por UART",
            description: "Sondeo de la UART: 1/0 LEDs, p degradado, c borra, otra tecla hace eco.",
            source: include_str!("../examples_asm/10_uart_console_soc.s"),
            recommended: predictor(PredictorKind::BtbTwoBit),
            soc: true,
        },
    ]
}

/// Busca un ejemplo por identificador, con o sin la extensión `.s`.
pub fn find(id: &str) -> Option<Example> {
    let id = id.strip_suffix(".s").unwrap_or(id);
    all().into_iter().find(|e| e.id == id)
}
