//! API REST bajo `/api`.

use crate::session::{valid_id, Session, Sessions, Shared, DEFAULT_SESSION};
use crate::soc_api;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Multipart, Query, Request};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rv32_core::assembler::{assemble, AsmError};
use rv32_core::config::SimConfig;
use rv32_core::memory::Segment;
use rv32_core::program::{ListingEntry, ProgramKind};
use rv32_core::simulator::{StateView, StopReason};
use rv32_core::{elf, examples};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Límite duro de ciclos por petición: un bucle infinito nunca bloquea el servidor.
pub const MAX_CYCLES_PER_REQUEST: u64 = 100_000;
/// Tiempo máximo simulando por petición. Solo se alcanza con programas que imprimen cadenas
/// enormes sin parar; la respuesta indica entonces menos pasos de los pedidos.
pub(crate) const MAX_RUN_TIME: Duration = Duration::from_secs(2);
/// Cada cuántos ciclos se comprueba [`MAX_RUN_TIME`].
const RUN_SLICE: u64 = 500;
/// Tamaño máximo de una petición (los ELF son lo más grande que se sube).
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_SOURCE: usize = 1024 * 1024;
const MAX_MEMORY_READ: u32 = 4096;
const MAX_BREAKPOINTS: usize = 4096;

pub fn router(sessions: Arc<Sessions>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/examples", get(list_examples))
        .route("/program", get(program))
        .route("/state", get(state))
        .route("/memory", get(memory))
        .route("/load/asm", post(load_asm))
        .route("/load/elf", post(load_elf))
        .route("/config", post(config))
        .route("/step", post(step))
        .route("/step-back", post(step_back))
        .route("/run", post(run))
        .route("/reset", post(reset))
        .route("/breakpoints", post(breakpoints))
        .route("/run-burst", post(soc_api::run_burst))
        .route("/soc/framebuffer", get(soc_api::framebuffer))
        .route("/soc/input", post(soc_api::input))
        .route("/soc/uart/send", post(soc_api::uart_send))
        .route("/soc/switches", post(soc_api::switches))
        .fallback(|| async { ApiError::new(StatusCode::NOT_FOUND, "ruta de la API desconocida") })
        .method_not_allowed_fallback(|| async {
            ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "método no permitido en esta ruta",
            )
        })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::from_fn(same_origin))
        .with_state(sessions)
}

/// Impide que otra página web abierta en el mismo navegador maneje el simulador. Los clientes
/// que no son navegadores no envían estas cabeceras y pasan sin más.
async fn same_origin(req: Request, next: Next) -> Response {
    if req.method() == Method::POST && from_other_site(req.headers()) {
        return ApiError::new(StatusCode::FORBIDDEN, "petición desde otro sitio web")
            .into_response();
    }
    next.run(req).await
}

fn from_other_site(headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match (text("sec-fetch-site"), text("origin")) {
        (Some(site), _) => !matches!(site, "same-origin" | "none"),
        (None, Some(origin)) => origin
            .split_once("://")
            .is_none_or(|(_, host)| Some(host) != text("host")),
        (None, None) => false,
    }
}

// ---------------------------------------------------------------------------
// Errores y extractores
// ---------------------------------------------------------------------------

/// Error con cuerpo JSON: `{"ok": false, "error": "...", "diagnostics": [...]}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
    diagnostics: Vec<AsmError>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        ApiError {
            status,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }
    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "ok": false,
            "error": self.message,
            "diagnostics": self.diagnostics,
        });
        (self.status, Json(body)).into_response()
    }
}

impl From<BytesRejection> for ApiError {
    fn from(r: BytesRejection) -> Self {
        if r.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::new(
                r.status(),
                format!("la petición supera el máximo de {} MiB", MAX_BODY >> 20),
            )
        } else {
            ApiError::new(r.status(), r.body_text())
        }
    }
}
impl From<JsonRejection> for ApiError {
    fn from(r: JsonRejection) -> Self {
        match r {
            JsonRejection::BytesRejection(b) => b.into(),
            r => ApiError::new(r.status(), format!("JSON no válido: {}", r.body_text())),
        }
    }
}
impl From<QueryRejection> for ApiError {
    fn from(r: QueryRejection) -> Self {
        ApiError::bad_request(format!("parámetros no válidos: {}", r.body_text()))
    }
}

/// Cuerpo JSON. Un cuerpo vacío equivale a `{}`, de modo que `curl -X POST …/step` funciona.
pub(crate) struct Body<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim_start().starts_with("application/json"));
        let bytes = Bytes::from_request(req, state).await?;
        if !is_json && !bytes.is_empty() {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "se esperaba Content-Type: application/json",
            ));
        }
        parse(&bytes)
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<Body<T>, ApiError> {
    let bytes = if bytes.is_empty() { b"{}" } else { bytes };
    serde_json::from_slice(bytes)
        .map(Body)
        .map_err(|e| ApiError::bad_request(format!("JSON no válido: {e}")))
}

/// Dirección o contador: número JSON o cadena `"0x..."` / decimal.
#[derive(Clone, Copy, Debug)]
struct Address(u32);

impl std::str::FromStr for Address {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let t = s.trim();
        let r = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            Some(h) if h.starts_with('+') => return Err(format!("dirección no válida: «{s}»")),
            Some(h) => u32::from_str_radix(h, 16),
            None => t.parse(),
        };
        r.map(Address)
            .map_err(|_| format!("dirección no válida: «{s}»"))
    }
}
impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Num(u32),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Num(n) => Ok(Address(n)),
            Raw::Text(s) => s.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// Sesión indicada por la cabecera `X-Session-Id`.
pub(crate) struct Current(Shared);

impl FromRequestParts<Arc<Sessions>> for Current {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        sessions: &Arc<Sessions>,
    ) -> Result<Self, ApiError> {
        let id = match parts.headers.get("x-session-id") {
            None => DEFAULT_SESSION,
            Some(v) => v.to_str().ok().filter(|s| valid_id(s)).ok_or_else(|| {
                ApiError::bad_request("X-Session-Id debe tener de 8 a 64 letras, dígitos o guiones")
            })?,
        };
        sessions.get(id).map(Current).map_err(ApiError::internal)
    }
}

impl Current {
    /// Ejecuta `f` con la sesión bloqueada, fuera de los hilos de E/S.
    pub(crate) async fn with<T: Send + 'static>(
        self,
        f: impl FnOnce(&mut Session) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let mut session = self.0.lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut session))
            .await
            .map_err(|_| ApiError::internal("fallo interno del simulador"))?
    }
}

// ---------------------------------------------------------------------------
// Respuestas
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct MemoryBlock {
    addr: u32,
    /// Bytes en hexadecimal, dos dígitos por byte.
    hex: String,
    /// `1` si el byte está mapeado, `0` si no.
    mapped: String,
}

fn read_memory(s: &Session, addr: u32, len: u32) -> MemoryBlock {
    let len = len.min(MAX_MEMORY_READ);
    let mut bytes = vec![0; len as usize];
    let arch = s.sim.arch();
    arch.sys.peek_bytes(addr, &mut bytes);
    let mapped = (0..len)
        .map(|i| {
            let a = addr.wrapping_add(i);
            if arch.sys.is_mapped(a) {
                '1'
            } else {
                '0'
            }
        })
        .collect();
    MemoryBlock {
        addr,
        hex: bytes.iter().map(|b| format!("{b:02x}")).collect(),
        mapped,
    }
}

#[derive(Serialize)]
struct Windows {
    pc: MemoryBlock,
    sp: MemoryBlock,
    requested: Option<MemoryBlock>,
}

#[derive(Serialize)]
struct FullState {
    program_id: u64,
    program_name: String,
    #[serde(flatten)]
    view: StateView,
    memory: Windows,
}

fn full_state(s: &Session, requested: Option<(u32, u32)>) -> FullState {
    let view = s.sim.view();
    let around = |a: u32| read_memory(s, (a & !15).saturating_sub(16), 64);
    FullState {
        program_id: s.program_id,
        program_name: s.name.clone(),
        memory: Windows {
            pc: around(view.pc),
            sp: around(view.registers[2]),
            requested: requested.map(|(a, n)| read_memory(s, a, n)),
        },
        view,
    }
}

#[derive(Serialize)]
struct ProgramInfo {
    program_id: u64,
    name: String,
    kind: ProgramKind,
    entry: u32,
    listing: Vec<ListingEntry>,
    symbols: BTreeMap<String, u32>,
    segments: Vec<Segment>,
}

fn program_info(s: &Session) -> ProgramInfo {
    let p = s.sim.program();
    ProgramInfo {
        program_id: s.program_id,
        name: s.name.clone(),
        kind: p.kind,
        entry: p.entry,
        listing: p.listing.clone(),
        symbols: p.symbols.clone(),
        segments: p.segments.clone(),
    }
}

/// Serializa dentro del hilo bloqueante: un estado grande no debe ocupar el de E/S.
pub(crate) fn reply(value: &impl Serialize) -> Result<Response, ApiError> {
    let body = serde_json::to_vec(value)
        .map_err(|e| ApiError::internal(format!("no se pudo serializar la respuesta: {e}")))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

#[derive(Serialize)]
struct Loaded {
    ok: bool,
    program: ProgramInfo,
    state: FullState,
}

fn loaded(s: &Session) -> Result<Response, ApiError> {
    reply(&Loaded {
        ok: true,
        program: program_info(s),
        state: full_state(s, None),
    })
}

#[derive(Serialize)]
struct Moved {
    ok: bool,
    /// Pasos avanzados o retrocedidos.
    steps: u64,
    /// Solo en `run`: por qué se detuvo.
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<StopReason>,
    state: FullState,
}

// ---------------------------------------------------------------------------
// Rutas
// ---------------------------------------------------------------------------

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "name": "rv32-studio",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn list_examples() -> Json<Value> {
    Json(json!({ "examples": examples::all() }))
}

async fn program(current: Current) -> Result<Response, ApiError> {
    current.with(|s| reply(&program_info(s))).await
}

#[derive(Deserialize)]
struct StateQuery {
    mem: Option<String>,
    len: Option<u32>,
}

async fn state(
    current: Current,
    query: Result<Query<StateQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(q) = query?;
    let requested = match q.mem {
        Some(a) => {
            let addr: Address = a.parse().map_err(ApiError::bad_request)?;
            Some((addr.0, q.len.unwrap_or(256)))
        }
        None => None,
    };
    current
        .with(move |s| reply(&full_state(s, requested)))
        .await
}

#[derive(Deserialize)]
struct MemoryQuery {
    addr: String,
    len: Option<u32>,
}

async fn memory(
    current: Current,
    query: Result<Query<MemoryQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(q) = query?;
    let addr: Address = q.addr.parse().map_err(ApiError::bad_request)?;
    let len = q.len.unwrap_or(256);
    if !(1..=MAX_MEMORY_READ).contains(&len) {
        return Err(ApiError::bad_request(format!(
            "len debe estar entre 1 y {MAX_MEMORY_READ}"
        )));
    }
    current
        .with(move |s| {
            let block = read_memory(s, addr.0, len);
            let writes: Vec<_> = s.sim.arch().sys.recent_writes().copied().collect();
            reply(&json!({
                "program_id": s.program_id,
                "cycle": s.sim.arch().cycle,
                "addr": block.addr,
                "len": len,
                "hex": block.hex,
                "mapped": block.mapped,
                "recent_writes": writes,
            }))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadAsm {
    source: String,
    name: Option<String>,
    /// Hardware con el que arrancar; por defecto se conserva el actual.
    config: Option<Value>,
}

async fn load_asm(current: Current, body: Body<LoadAsm>) -> Result<Response, ApiError> {
    let Body(req) = body;
    if req.source.len() > MAX_SOURCE {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "el código fuente supera 1 MiB",
        ));
    }
    current
        .with(move |s| {
            let cfg = match &req.config {
                Some(patch) => patched_config(s.sim.config(), patch)?,
                None => s.sim.config().clone(),
            };
            let program = assemble(&req.source).map_err(|diagnostics| ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                message: match diagnostics.as_slice() {
                    [one] => one.to_string(),
                    many => format!("{} errores de ensamblado", many.len()),
                },
                diagnostics,
            })?;
            let name = short_name(req.name, "programa.s");
            s.load(name, program, cfg).map_err(ApiError::bad_request)?;
            loaded(s)
        })
        .await
}

fn short_name(name: Option<String>, default: &str) -> String {
    match name {
        Some(n) if !n.trim().is_empty() => n.trim().chars().take(120).collect(),
        _ => default.to_owned(),
    }
}

/// Acepta el binario como cuerpo crudo o como primer campo de un `multipart/form-data`.
async fn load_elf(current: Current, req: Request) -> Result<Response, ApiError> {
    let is_multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/form-data"));
    let header_name = req
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (name, bytes) = if is_multipart {
        let bad = |e: axum::extract::multipart::MultipartError| {
            ApiError::new(
                e.status(),
                format!("formulario no válido: {}", e.body_text()),
            )
        };
        let mut form = Multipart::from_request(req, &())
            .await
            .map_err(|e| ApiError::new(e.status(), e.body_text()))?;
        let field = form
            .next_field()
            .await
            .map_err(bad)?
            .ok_or_else(|| ApiError::bad_request("el formulario no contiene ningún fichero"))?;
        let name = field.file_name().map(str::to_owned);
        (name, field.bytes().await.map_err(bad)?)
    } else {
        (header_name, Bytes::from_request(req, &()).await?)
    };
    current
        .with(move |s| {
            let program = elf::load(&bytes)
                .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
            let cfg = s.sim.config().clone();
            s.load(short_name(name, "programa.elf"), program, cfg)
                .map_err(ApiError::bad_request)?;
            loaded(s)
        })
        .await
}

/// Aplica un parche parcial (`{"l1d": {"enabled": true}}`) sobre la configuración actual.
fn patched_config(current: &SimConfig, patch: &Value) -> Result<SimConfig, ApiError> {
    fn merge(base: &mut Value, patch: &Value) {
        match (base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    match b.get_mut(k) {
                        Some(slot) => merge(slot, v),
                        // Se conserva para que la deserialización la rechace por su nombre.
                        None => {
                            b.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
            (b, p) => *b = p.clone(),
        }
    }
    if !patch.is_object() {
        return Err(ApiError::bad_request("la configuración debe ser un objeto"));
    }
    let mut value = serde_json::to_value(current).map_err(|e| ApiError::internal(e.to_string()))?;
    merge(&mut value, patch);
    let cfg: SimConfig = serde_json::from_value(value)
        .map_err(|e| ApiError::bad_request(format!("configuración no válida: {e}")))?;
    cfg.validate().map_err(ApiError::bad_request)?;
    Ok(cfg)
}

async fn config(current: Current, body: Body<Value>) -> Result<Response, ApiError> {
    let Body(patch) = body;
    current
        .with(move |s| {
            let cfg = patched_config(s.sim.config(), &patch)?;
            s.sim.set_config(cfg).map_err(ApiError::bad_request)?;
            moved(s, 0, None)
        })
        .await
}

fn moved(s: &Session, steps: u64, stop: Option<StopReason>) -> Result<Response, ApiError> {
    reply(&Moved {
        ok: true,
        steps,
        stop,
        state: full_state(s, None),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepRequest {
    #[serde(default = "one")]
    cycles: u64,
}
fn one() -> u64 {
    1
}

async fn step(current: Current, body: Body<StepRequest>) -> Result<Response, ApiError> {
    let n = body.0.cycles.min(MAX_CYCLES_PER_REQUEST);
    current
        .with(move |s| {
            let start = Instant::now();
            let mut steps = 0;
            while steps < n && s.sim.halt().is_none() && start.elapsed() < MAX_RUN_TIME {
                steps += s.sim.step((n - steps).min(RUN_SLICE));
            }
            moved(s, steps, None)
        })
        .await
}

async fn step_back(current: Current, body: Body<StepRequest>) -> Result<Response, ApiError> {
    let n = body.0.cycles;
    current
        .with(move |s| {
            let steps = s.sim.step_back(n);
            moved(s, steps, None)
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    max_cycles: Option<u64>,
}

async fn run(current: Current, body: Body<RunRequest>) -> Result<Response, ApiError> {
    let max = body
        .0
        .max_cycles
        .unwrap_or(MAX_CYCLES_PER_REQUEST)
        .min(MAX_CYCLES_PER_REQUEST);
    current
        .with(move |s| {
            let before = s.sim.tick_count();
            let start = (Instant::now(), s.sim.arch().cycle);
            let stop = loop {
                let left = max.saturating_sub(s.sim.arch().cycle - start.1);
                let stop = s.sim.run(left.min(RUN_SLICE));
                let last = left <= RUN_SLICE || start.0.elapsed() >= MAX_RUN_TIME;
                if last || !matches!(stop, StopReason::MaxCycles) {
                    break stop;
                }
            };
            moved(s, s.sim.tick_count() - before, Some(stop))
        })
        .await
}

async fn reset(current: Current) -> Result<Response, ApiError> {
    current
        .with(|s| {
            s.sim.reset();
            moved(s, 0, None)
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BreakpointRequest {
    pcs: Vec<Address>,
}

async fn breakpoints(
    current: Current,
    body: Body<BreakpointRequest>,
) -> Result<Response, ApiError> {
    let pcs = body.0.pcs;
    if pcs.len() > MAX_BREAKPOINTS {
        return Err(ApiError::bad_request(format!(
            "demasiados breakpoints (máximo {MAX_BREAKPOINTS})"
        )));
    }
    current
        .with(move |s| {
            for Address(pc) in &pcs {
                let code = s
                    .sim
                    .segments()
                    .iter()
                    .any(|seg| seg.executable && seg.contains(*pc));
                if pc % 4 != 0 || !code {
                    return Err(ApiError::bad_request(format!(
                        "0x{pc:08x} no es la dirección de una instrucción"
                    )));
                }
            }
            s.sim.set_breakpoints(pcs.iter().map(|a| a.0));
            let set: Vec<u32> = s.sim.breakpoints().iter().copied().collect();
            reply(&json!({ "ok": true, "program_id": s.program_id, "breakpoints": set }))
        })
        .await
}
