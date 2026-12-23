//! Rutas del SoC: ráfagas, pantalla y entradas externas.

use crate::api::{reply, ApiError, Body, Current, MAX_CYCLES_PER_REQUEST, MAX_RUN_TIME};
use crate::session::Session;
use axum::extract::rejection::QueryRejection;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::Response;
use rv32_core::cache::Amat;
use rv32_core::metrics::Metrics;
use rv32_core::simulator::{Burst, HaltView, SocState, StopReason};
use rv32_core::soc::{Soc, BUTTON_MASK, FB_SIDE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

/// Código ASCII que encola cada botón al pulsarse, en el orden de los bits de `INPUT_STATE`.
const BUTTON_KEYS: [u8; 6] = *b"wsad \n";
/// Bytes por petición a la UART.
const MAX_UART: usize = 4096;

/// Pantalla en formato compacto: 4096 píxeles RGB de 24 bits, por filas, en base64.
#[derive(Serialize)]
struct Framebuffer {
    /// `false` si el cliente ya tiene este contenido; entonces no se envían los píxeles.
    dirty: bool,
    /// Identifica el contenido. Se devuelve en `since` para no recibir dos veces lo mismo.
    version: String,
    /// Fotogramas confirmados con `FB_COMMIT`.
    frame_id: u32,
    width: usize,
    height: usize,
    encoding: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pixels: Option<String>,
}

fn framebuffer_view(soc: &Soc, since: Option<&str>) -> Framebuffer {
    let screen = soc.screen();
    // FNV-1a sobre el contenido: sigue siendo válido tras retroceder, reiniciar o cambiar de
    // programa, donde un contador se repetiría.
    let hash = screen.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, p| {
        (h ^ (*p & 0x00FF_FFFF) as u64).wrapping_mul(0x0000_0100_0000_01B3)
    });
    let version = format!("{hash:016x}");
    let dirty = since != Some(version.as_str());
    Framebuffer {
        dirty,
        version,
        frame_id: soc.frames(),
        width: FB_SIDE,
        height: FB_SIDE,
        encoding: "rgb24-base64",
        pixels: dirty.then(|| encode_pixels(screen)),
    }
}

/// Cada píxel son 3 bytes, es decir, exactamente 4 caracteres de base64 sin relleno.
fn encode_pixels(pixels: &[u32]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(pixels.len() * 4);
    for p in pixels {
        for shift in [18, 12, 6, 0] {
            out.push(DIGITS[(p >> shift & 63) as usize] as char);
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BurstRequest {
    #[serde(alias = "cycles")]
    max_cycles: Option<u64>,
    /// No guardar historial ni diagrama espacio-tiempo.
    #[serde(default)]
    fast_mode: bool,
    #[serde(default)]
    stop_on_frame_commit: bool,
    /// `version` de la última pantalla recibida.
    since: Option<String>,
}

/// Respuesta de una ráfaga: lo que cambia en cada fotograma, sin el estado completo.
#[derive(Serialize)]
struct BurstReply {
    ok: bool,
    program_id: u64,
    /// Ciclos e instrucciones de esta ráfaga.
    cycles: u64,
    instructions: u64,
    stop: StopReason,
    halt: Option<HaltView>,
    /// Ciclo y paso alcanzados.
    cycle: u64,
    tick: u64,
    metrics: Metrics,
    amat: Amat,
    soc: SocState,
    framebuffer: Framebuffer,
    /// Tiempo real de simulación.
    host_time_us: u64,
}

pub async fn run_burst(current: Current, body: Body<BurstRequest>) -> Result<Response, ApiError> {
    let Body(req) = body;
    let burst = Burst {
        max_cycles: req
            .max_cycles
            .unwrap_or(MAX_CYCLES_PER_REQUEST)
            .min(MAX_CYCLES_PER_REQUEST),
        fast: req.fast_mode,
        stop_on_frame_commit: req.stop_on_frame_commit,
    };
    current
        .with(move |s| {
            let before = (s.sim.arch().cycle, s.sim.arch().instret);
            let started = Instant::now();
            let stop = s.sim.run_burst(&burst, || started.elapsed() < MAX_RUN_TIME);
            let host_time_us = started.elapsed().as_micros() as u64;
            let arch = s.sim.arch();
            reply(&BurstReply {
                ok: true,
                program_id: s.program_id,
                cycles: arch.cycle - before.0,
                instructions: arch.instret - before.1,
                stop,
                halt: s.sim.halt().map(HaltView::from),
                cycle: arch.cycle,
                tick: s.sim.tick_count(),
                metrics: s.sim.metrics(),
                amat: arch.sys.amat(),
                soc: s.sim.soc_state(),
                framebuffer: framebuffer_view(&arch.sys.soc, req.since.as_deref()),
                host_time_us,
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct ScreenQuery {
    since: Option<String>,
}

pub async fn framebuffer(
    current: Current,
    query: Result<Query<ScreenQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(q) = query?;
    current
        .with(move |s| {
            let soc = &s.sim.arch().sys.soc;
            reply(&framebuffer_view(soc, q.since.as_deref()))
        })
        .await
}

/// Aplica una entrada y responde con el estado de los periféricos.
async fn apply(
    current: Current,
    f: impl FnOnce(&mut Soc) -> Value + Send + 'static,
) -> Result<Response, ApiError> {
    current
        .with(move |s: &mut Session| {
            let mut out = s.sim.with_soc(f);
            if let Value::Object(o) = &mut out {
                o.insert("ok".into(), true.into());
                o.insert("program_id".into(), s.program_id.into());
                o.insert("soc".into(), json!(s.sim.soc_state()));
            }
            reply(&out)
        })
        .await
}

/// Código ASCII como número, o carácter como cadena.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "key debe ser un carácter ASCII o su código, de 1 a 127"
)]
enum Key {
    Code(u8),
    Char(char),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputRequest {
    /// Máscara de botones pulsados, como en `INPUT_STATE`. Sin ella no cambian.
    #[serde(alias = "mask", alias = "buttons")]
    state: Option<u32>,
    /// Tecla que se encola para `INPUT_LAST_KEY`. Sin ella, cada botón que pase a estar pulsado
    /// encola la suya: W, S, A, D, espacio o salto de línea.
    key: Option<Key>,
}

pub async fn input(current: Current, body: Body<InputRequest>) -> Result<Response, ApiError> {
    let Body(req) = body;
    if req.state.is_some_and(|m| m & !BUTTON_MASK != 0) {
        return Err(ApiError::bad_request(format!(
            "state es una máscara de {} botones (0 a {BUTTON_MASK})",
            BUTTON_KEYS.len()
        )));
    }
    let key = match req.key {
        None => None,
        Some(Key::Code(c)) => Some(c),
        Some(Key::Char(c)) => Some(u8::try_from(c).unwrap_or(u8::MAX)),
    };
    // El 0 significa «no hay tecla» en INPUT_LAST_KEY.
    if key.is_some_and(|k| k == 0 || !k.is_ascii()) {
        return Err(ApiError::bad_request(
            "key debe ser un carácter ASCII o su código, de 1 a 127",
        ));
    }
    apply(current, move |soc| {
        let pressed = req.state.map_or(0, |m| m & !soc.buttons());
        if let Some(m) = req.state {
            soc.set_buttons(m);
        }
        match key {
            Some(k) => soc.push_key(k),
            None => {
                for (bit, k) in BUTTON_KEYS.into_iter().enumerate() {
                    if pressed >> bit & 1 != 0 {
                        soc.push_key(k);
                    }
                }
            }
        }
        json!({ "state": soc.buttons() })
    })
    .await
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "data debe ser un texto o una lista de bytes, de 0 a 255"
)]
enum UartData {
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UartRequest {
    /// Texto, o lista de bytes.
    #[serde(alias = "text", alias = "bytes")]
    data: UartData,
}

pub async fn uart_send(current: Current, body: Body<UartRequest>) -> Result<Response, ApiError> {
    let bytes = match body.0.data {
        UartData::Text(t) => t.into_bytes(),
        UartData::Bytes(b) => b,
    };
    if bytes.len() > MAX_UART {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("como máximo {MAX_UART} bytes por envío"),
        ));
    }
    apply(current, move |soc| {
        let accepted = soc.uart_receive(&bytes);
        // Lo que no cabe en la FIFO se pierde, como en una UART sin control de flujo.
        json!({ "accepted": accepted, "dropped": bytes.len() - accepted })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchesRequest {
    /// Un bit por interruptor; SW0 es el menos significativo.
    #[serde(alias = "switches", alias = "value")]
    state: u8,
}

pub async fn switches(current: Current, body: Body<SwitchesRequest>) -> Result<Response, ApiError> {
    let state = body.0.state;
    apply(current, move |soc| {
        soc.set_switches(state);
        json!({ "switches": state })
    })
    .await
}
