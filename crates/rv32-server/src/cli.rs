//! Línea de órdenes: `serve`, `run`, `examples` y `healthcheck`.

use clap::{Args, Parser, Subcommand, ValueEnum};
use rv32_core::assembler::assemble;
use rv32_core::config::{CacheConfig, Mode, PredictorKind, Replacement, SimConfig, WritePolicy};
use rv32_core::isa::ABI_NAMES;
use rv32_core::machine::Halt;
use rv32_core::metrics::Metrics;
use rv32_core::program::Program;
use rv32_core::simulator::{Simulator, StopReason};
use rv32_core::{elf, examples};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Código de salida: fichero ilegible, error de ensamblado o configuración no válida.
pub const EXIT_USAGE: u8 = 2;
/// Código de salida: el programa simulado terminó con una excepción.
pub const EXIT_TRAP: u8 = 3;
/// Código de salida: se agotó `--max-cycles`.
pub const EXIT_TIMEOUT: u8 = 4;

#[derive(Parser)]
#[command(
    name = "rv32-studio",
    version,
    about = "Simulador educativo de RISC-V (RV32IM + Zicsr) con pipeline, cachés e interfaz web"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Arranca el servidor web (lo que se hace si no se indica nada)
    Serve(ServeArgs),
    /// Ejecuta un programa en la terminal, sin interfaz
    Run(Box<RunArgs>),
    /// Lista los ejemplos incrustados o imprime el código de uno
    Examples {
        /// Identificador del ejemplo, p. ej. 01_fibonacci
        id: Option<String>,
    },
    /// Comprueba que un servidor local responde (para el HEALTHCHECK de Docker)
    Healthcheck {
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
}

#[derive(Args, Clone)]
pub struct ServeArgs {
    /// Dirección en la que escuchar
    #[arg(long, default_value = "0.0.0.0")]
    pub host: String,
    /// Puerto TCP (0 = uno libre cualquiera)
    #[arg(long, default_value_t = 8080)]
    pub port: u16,
    /// Abre el navegador al arrancar
    #[arg(long)]
    pub open: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Single,
    Pipeline,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum PredictorArg {
    NotTaken,
    #[value(name = "1bit")]
    OneBit,
    #[value(name = "2bit")]
    TwoBit,
    Btb,
}

#[derive(Args)]
pub struct RunArgs {
    /// Fichero .s o ELF, o `example:ID` para un ejemplo incrustado
    pub file: String,
    #[arg(long, value_enum, default_value = "pipeline")]
    pub mode: ModeArg,
    #[arg(long, value_enum, default_value = "on")]
    pub forwarding: Switch,
    #[arg(long, value_enum, default_value = "not-taken")]
    pub predictor: PredictorArg,
    /// L1 de instrucciones: on, off o lista `sets=16,ways=2,line=16,repl=lru,policy=wb,alloc=on,penalty=10`
    #[arg(long, value_name = "SPEC", default_value = "off", value_parser = parse_cache)]
    pub cache_l1i: CacheConfig,
    /// L1 de datos, con el mismo formato
    #[arg(long, value_name = "SPEC", default_value = "off", value_parser = parse_cache)]
    pub cache_l1d: CacheConfig,
    /// Permite accesos a memoria no alineados
    #[arg(long)]
    pub allow_misaligned: bool,
    /// Ciclos simulados como máximo
    #[arg(long, default_value_t = 200_000)]
    pub max_cycles: u64,
    /// Escribe el resultado completo en JSON
    #[arg(long)]
    pub json: bool,
}

/// Interpreta la especificación de una caché.
pub fn parse_cache(spec: &str) -> Result<CacheConfig, String> {
    let mut c = CacheConfig::default();
    match spec {
        "off" => return Ok(c),
        "on" => {
            c.enabled = true;
            return Ok(c);
        }
        _ => c.enabled = true,
    }
    for part in spec.split(',') {
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| format!("«{part}» no tiene la forma clave=valor"))?;
        let number = || {
            value
                .parse::<u32>()
                .map_err(|_| format!("{key}: «{value}» no es un número"))
        };
        match key {
            "sets" => c.num_sets = number()?,
            "ways" => c.ways = number()?,
            "line" => c.line_size_bytes = number()?,
            "penalty" => c.miss_penalty_cycles = number()?,
            "repl" => {
                c.replacement = match value {
                    "lru" => Replacement::Lru,
                    "fifo" => Replacement::Fifo,
                    "random" => Replacement::Random,
                    _ => return Err("repl debe ser lru, fifo o random".into()),
                }
            }
            "policy" => {
                c.write_policy = match value {
                    "wb" => WritePolicy::WriteBack,
                    "wt" => WritePolicy::WriteThrough,
                    _ => return Err("policy debe ser wb o wt".into()),
                }
            }
            "alloc" => {
                c.write_allocate = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err("alloc debe ser on u off".into()),
                }
            }
            _ => {
                return Err(format!(
                    "clave desconocida «{key}» (sets, ways, line, repl, policy, alloc, penalty)"
                ))
            }
        }
    }
    c.validate()?;
    Ok(c)
}

impl RunArgs {
    fn config(&self) -> SimConfig {
        SimConfig {
            mode: match self.mode {
                ModeArg::Single => Mode::Single,
                ModeArg::Pipeline => Mode::Pipeline,
            },
            forwarding: self.forwarding == Switch::On,
            branch_predictor: match self.predictor {
                PredictorArg::NotTaken => PredictorKind::AlwaysNotTaken,
                PredictorArg::OneBit => PredictorKind::OneBit,
                PredictorArg::TwoBit => PredictorKind::TwoBitSaturating,
                PredictorArg::Btb => PredictorKind::BtbTwoBit,
            },
            l1i: self.cache_l1i.clone(),
            l1d: self.cache_l1d.clone(),
            allow_misaligned: self.allow_misaligned,
        }
    }
}

fn load_program(file: &str) -> Result<Program, String> {
    let build = |name: &str, src: &str| {
        assemble(src).map_err(|errors| {
            errors
                .iter()
                .map(|e| format!("{name}: {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
    };
    if let Some(id) = file.strip_prefix("example:") {
        let e = examples::find(id).ok_or_else(|| {
            let ids: Vec<_> = examples::all().iter().map(|e| e.id).collect();
            format!(
                "no existe el ejemplo «{id}»; disponibles: {}",
                ids.join(", ")
            )
        })?;
        return build(e.id, e.source);
    }
    let path = PathBuf::from(file);
    let bytes = std::fs::read(&path).map_err(|e| format!("no se puede leer {file}: {e}"))?;
    if elf::is_elf(&bytes) {
        return elf::load(&bytes).map_err(|e| format!("{file}: {e}"));
    }
    let src = String::from_utf8(bytes)
        .map_err(|_| format!("{file}: no es un ELF ni un fichero de texto UTF-8"))?;
    build(file, &src)
}

/// Ejecuta `run`. Devuelve el código de salida del proceso.
pub fn run(args: &RunArgs, out: &mut impl Write) -> Result<u8, String> {
    let program = load_program(&args.file)?;
    let mut sim = Simulator::new(program, args.config())?;
    let started = Instant::now();
    let stop = sim.run(args.max_cycles);
    let elapsed = started.elapsed();

    let io = |e: std::io::Error| format!("error de escritura: {e}");
    if args.json {
        let report = report_json(&sim, stop, elapsed);
        writeln!(out, "{report:#}").map_err(io)?;
    } else {
        print_report(out, &sim, stop, elapsed).map_err(io)?;
    }
    Ok(match (stop, sim.halt()) {
        // Como en un proceso real, el código de salida del programa es el de la orden.
        (StopReason::Halted, Some(Halt::Exit { code })) => code as u8,
        (StopReason::Halted, Some(Halt::Trap { .. })) => EXIT_TRAP,
        (StopReason::MaxCycles, _) => EXIT_TIMEOUT,
        _ => 0,
    })
}

fn stop_message(sim: &Simulator, stop: StopReason) -> String {
    match (stop, sim.halt()) {
        (StopReason::Halted, Some(h)) => h.to_string(),
        (StopReason::Ebreak, _) => "detenido en ebreak".into(),
        (StopReason::MaxCycles, _) => "se agotó --max-cycles sin terminar".into(),
        (StopReason::Breakpoint { pc }, _) => format!("breakpoint en 0x{pc:08x}"),
        (StopReason::Halted, None) => "terminado".into(),
    }
}

fn report_json(sim: &Simulator, stop: StopReason, elapsed: Duration) -> serde_json::Value {
    let arch = sim.arch();
    let named: serde_json::Map<_, _> = ABI_NAMES
        .iter()
        .zip(arch.regs)
        .map(|(n, v)| ((*n).to_owned(), v.into()))
        .collect();
    let cache = |c: Option<&rv32_core::cache::Cache>| {
        c.map(|c| json!({ "stats": c.stats(), "hit_rate": c.stats().hit_rate() }))
    };
    json!({
        "stop": stop,
        "message": stop_message(sim, stop),
        "halt": arch.halt,
        "config": sim.config(),
        "metrics": sim.metrics(),
        "registers": named,
        "console": arch.console.text(),
        "l1i": cache(arch.sys.l1i()),
        "l1d": cache(arch.sys.l1d()),
        "host_time_ms": elapsed.as_secs_f64() * 1000.0,
    })
}

fn print_report(
    out: &mut impl Write,
    sim: &Simulator,
    stop: StopReason,
    elapsed: Duration,
) -> std::io::Result<()> {
    let arch = sim.arch();
    out.write_all(arch.console.bytes())?;
    if !arch.console.bytes().is_empty() && !arch.console.bytes().ends_with(b"\n") {
        writeln!(out)?;
    }
    let m: Metrics = sim.metrics();
    writeln!(out, "── {}", stop_message(sim, stop))?;
    writeln!(
        out,
        "   ciclos {}   instrucciones {}   CPI {}",
        m.cycles,
        m.instructions_retired,
        m.cpi.map_or_else(|| "–".into(), |c| format!("{c:.3}"))
    )?;
    if sim.config().mode == Mode::Pipeline {
        writeln!(
            out,
            "   stalls: datos {} (load-use {}), caché {}   flushes {}   adelantamientos {}",
            m.data_stalls, m.load_use_stalls, m.cache_stalls, m.flushes, m.forwarding_events
        )?;
        if let Some(acc) = m.branch_accuracy {
            writeln!(
                out,
                "   saltos {}   fallos de predicción {}   precisión {:.1} %",
                m.branch_total,
                m.branch_mispredictions,
                acc * 100.0
            )?;
        }
    }
    for (name, c) in [("L1I", arch.sys.l1i()), ("L1D", arch.sys.l1d())] {
        if let Some(rate) = c.and_then(|c| c.stats().hit_rate()) {
            let accesses = c.map_or(0, |c| c.stats().accesses);
            writeln!(
                out,
                "   {name}: {accesses} accesos, {:.1} % de aciertos",
                rate * 100.0
            )?;
        }
    }
    writeln!(out, "   simulado en {:.2} ms", elapsed.as_secs_f64() * 1e3)
}

/// Ejecuta `examples`.
pub fn list_examples(id: Option<&str>, out: &mut impl Write) -> Result<u8, String> {
    let io = |e: std::io::Error| format!("error de escritura: {e}");
    match id {
        Some(id) => {
            let e = examples::find(id).ok_or_else(|| format!("no existe el ejemplo «{id}»"))?;
            out.write_all(e.source.as_bytes()).map_err(io)?;
        }
        None => {
            for e in examples::all() {
                writeln!(out, "{:<24} {}", e.id, e.description).map_err(io)?;
            }
        }
    }
    Ok(0)
}

/// Ejecuta `healthcheck` sin depender de `curl` en la imagen de Docker.
pub fn healthcheck(port: u16) -> Result<u8, String> {
    let timeout = Duration::from_secs(3);
    let probe = || -> std::io::Result<String> {
        let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout)?;
        s.set_read_timeout(Some(timeout))?;
        s.set_write_timeout(Some(timeout))?;
        s.write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut reply = String::new();
        s.take(4096).read_to_string(&mut reply)?;
        Ok(reply)
    };
    match probe() {
        Ok(r) if r.starts_with("HTTP/1.1 200") => Ok(0),
        Ok(r) => Err(format!(
            "respuesta inesperada: {}",
            r.lines().next().unwrap_or("(vacía)")
        )),
        Err(e) => Err(format!("el servidor no responde en el puerto {port}: {e}")),
    }
}
