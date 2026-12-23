//! Fachada del simulador: motor + historial + puntos de ruptura.

use crate::cache::{Amat, CacheView, L2Summary, L2View, WriteRecord};
use crate::config::{Mode, SimConfig};
use crate::disasm::{disassemble_at, SymbolMap};
use crate::machine::{Arch, Halt, RegWrite};
use crate::memory::Segment;
use crate::metrics::Metrics;
use crate::mmode::MachineView;
use crate::pipeline::{Pipeline, PipelineView};
use crate::program::Program;
use crate::single_cycle::SingleCycle;
use crate::snapshot::History;
use crate::soc::{Soc, SocView};
use serde::Serialize;
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

#[derive(Clone)]
enum Engine {
    Single(Box<SingleCycle>),
    Pipeline(Box<Pipeline>),
}

impl Engine {
    fn new(program: &Program, cfg: &SimConfig) -> Self {
        match cfg.mode {
            Mode::Single => Engine::Single(Box::new(SingleCycle::new(program, cfg))),
            Mode::Pipeline => Engine::Pipeline(Box::new(Pipeline::new(program, cfg))),
        }
    }
    fn arch(&self) -> &Arch {
        match self {
            Engine::Single(m) => &m.arch,
            Engine::Pipeline(m) => &m.arch,
        }
    }
    fn arch_mut(&mut self) -> &mut Arch {
        match self {
            Engine::Single(m) => &mut m.arch,
            Engine::Pipeline(m) => &mut m.arch,
        }
    }
    fn tick(&mut self) {
        match self {
            Engine::Single(m) => m.tick(),
            Engine::Pipeline(m) => m.tick(),
        }
    }
}

/// Motivo por el que termina [`Simulator::run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StopReason {
    /// El programa ha terminado; el detalle está en [`Halt`].
    Halted,
    Breakpoint {
        pc: u32,
    },
    Ebreak,
    MaxCycles,
    /// El programa ha escrito en `FB_COMMIT`.
    FrameCommit,
}

/// Opciones de [`Simulator::run_burst`].
#[derive(Clone, Copy, Debug)]
pub struct Burst {
    pub max_cycles: u64,
    /// No guardar historial ni diagrama espacio-tiempo: no se podrá retroceder más allá del
    /// final de la ráfaga. La simulación es exactamente la misma.
    pub fast: bool,
    /// Parar en cuanto se confirme un fotograma.
    pub stop_on_frame_commit: bool,
}

/// Cada cuántos ticks pregunta [`Simulator::run_burst`] si debe seguir.
const BURST_CHECK: u64 = 1024;

/// Máquina simulada completa.
#[derive(Clone)]
pub struct Simulator {
    program: Arc<Program>,
    symbols: Arc<SymbolMap>,
    config: SimConfig,
    engine: Engine,
    history: History<Engine>,
    /// Pasos ejecutados: ciclos en el pipeline, instrucciones en monociclo.
    tick: u64,
    breakpoints: BTreeSet<u32>,
    /// Breakpoints alcanzados y aún no notificados: `(id, pc)`.
    pending: VecDeque<(u64, u32)>,
    /// Ya se notificó el breakpoint situado en el punto de entrada (monociclo).
    entry_notified: bool,
}

impl Simulator {
    pub fn new(program: Program, config: SimConfig) -> Result<Self, String> {
        config.validate()?;
        let engine = Engine::new(&program, &config);
        let mut symbols = SymbolMap::new();
        for (name, addr) in &program.symbols {
            let slot = symbols.entry(*addr).or_insert_with(|| name.clone());
            if slot.starts_with('.') && !name.starts_with('.') {
                *slot = name.clone();
            }
        }
        Ok(Simulator {
            program: Arc::new(program),
            symbols: Arc::new(symbols),
            config,
            history: History::new(&engine),
            engine,
            tick: 0,
            breakpoints: BTreeSet::new(),
            pending: VecDeque::new(),
            entry_notified: false,
        })
    }

    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn config(&self) -> &SimConfig {
        &self.config
    }
    pub fn arch(&self) -> &Arch {
        self.engine.arch()
    }
    pub fn tick_count(&self) -> u64 {
        self.tick
    }
    pub fn halt(&self) -> Option<Halt> {
        self.arch().halt
    }
    pub fn breakpoints(&self) -> &BTreeSet<u32> {
        &self.breakpoints
    }
    pub fn set_breakpoints(&mut self, pcs: impl IntoIterator<Item = u32>) {
        self.breakpoints = pcs.into_iter().collect();
        self.pending.retain(|(_, pc)| self.breakpoints.contains(pc));
    }

    /// Vuelve al estado inicial del programa. Conserva los breakpoints.
    pub fn reset(&mut self) {
        // Los interruptores y los botones son físicos: un reinicio no los mueve.
        let soc = &self.engine.arch().sys.soc;
        let (switches, buttons) = (soc.switches(), soc.buttons());
        self.engine = Engine::new(&self.program, &self.config);
        let soc = &mut self.engine.arch_mut().sys.soc;
        soc.set_switches(switches);
        soc.set_buttons(buttons);
        self.history = History::new(&self.engine);
        self.tick = 0;
        self.pending.clear();
        self.entry_notified = false;
    }

    /// Cambia el hardware y reinicia.
    pub fn set_config(&mut self, config: SimConfig) -> Result<(), String> {
        config.validate()?;
        self.config = config;
        self.reset();
        Ok(())
    }

    fn advance(&mut self) {
        self.engine.tick();
        self.tick += 1;
        self.history.record(self.tick, &self.engine);
    }

    /// Avanza hasta `n` ticks, sin atender breakpoints. Devuelve los ejecutados.
    pub fn step(&mut self, n: u64) -> u64 {
        self.pending.clear();
        let start = self.tick;
        while self.tick - start < n && self.halt().is_none() {
            self.advance();
        }
        self.tick - start
    }

    /// Retrocede hasta `n` ticks. Devuelve los deshechos: menos de `n` si se agota el historial.
    pub fn step_back(&mut self, n: u64) -> u64 {
        let target = self
            .tick
            .saturating_sub(n)
            .max(self.history.oldest(self.tick));
        let undone = self.tick - target;
        if undone > 0 {
            if let Some((tick, engine)) = self.history.rewind(target) {
                self.engine = engine;
                self.tick = tick;
                while self.tick < target {
                    self.engine.tick();
                    self.tick += 1;
                }
                self.pending.clear();
            }
        }
        undone
    }

    /// Ejecuta hasta un breakpoint, `EBREAK`, el final del programa o `max_cycles` ciclos.
    ///
    /// En monociclo un breakpoint detiene antes de ejecutar la instrucción. En el pipeline, al
    /// terminar su ID: el momento en que deja de ser especulativa respecto a los saltos.
    pub fn run(&mut self, max_cycles: u64) -> StopReason {
        let burst = Burst {
            max_cycles,
            fast: false,
            stop_on_frame_commit: false,
        };
        self.run_burst(&burst, || true)
    }

    /// Como [`Simulator::run`], con más control. `keep_going` se consulta de vez en cuando; si
    /// devuelve `false`, la ráfaga termina antes de tiempo con [`StopReason::MaxCycles`].
    pub fn run_burst(&mut self, burst: &Burst, keep_going: impl FnMut() -> bool) -> StopReason {
        if !burst.fast || burst.max_cycles == 0 || self.halt().is_some() {
            return self.run_loop(burst, keep_going);
        }
        // Parar sin haber avanzado no debe borrar el pasado.
        if let Some(pc) = self.ready_breakpoint() {
            return StopReason::Breakpoint { pc };
        }
        let before = self.tick;
        self.set_gantt(false);
        let stop = self.run_loop(burst, keep_going);
        self.set_gantt(true);
        if self.tick != before {
            self.history.restart(self.tick, &self.engine);
        }
        stop
    }

    fn set_gantt(&mut self, on: bool) {
        if let Engine::Pipeline(m) = &mut self.engine {
            m.set_gantt(on);
        }
    }

    fn run_loop(&mut self, burst: &Burst, mut keep_going: impl FnMut() -> bool) -> StopReason {
        let max_cycles = burst.max_cycles;
        let start = self.arch().cycle;
        let mut until_check = BURST_CHECK;
        if let Engine::Single(m) = &self.engine {
            if self.tick == 0 && !self.entry_notified && self.breakpoints.contains(&m.pc) {
                self.entry_notified = true;
                return StopReason::Breakpoint { pc: m.pc };
            }
        }
        loop {
            if self.halt().is_some() {
                return StopReason::Halted;
            }
            if let Some(pc) = self.ready_breakpoint() {
                return StopReason::Breakpoint { pc };
            }
            if self.arch().cycle - start >= max_cycles {
                return StopReason::MaxCycles;
            }
            if until_check == 0 {
                if !keep_going() {
                    return StopReason::MaxCycles;
                }
                until_check = BURST_CHECK;
            }
            let frames = self.arch().sys.soc.frames();
            let printed = self.arch().console.requested();
            self.engine.tick();
            // Imprimir una cadena larga cuesta como muchos ciclos.
            let extra = (self.arch().console.requested() - printed) / 64;
            until_check = until_check.saturating_sub(1 + extra);
            self.tick += 1;
            if !burst.fast {
                self.history.record(self.tick, &self.engine);
            }
            match &self.engine {
                Engine::Single(m) => {
                    if m.arch.halt.is_none() && !m.is_waiting() && self.breakpoints.contains(&m.pc)
                    {
                        self.pending.push_back((0, m.pc));
                    }
                }
                Engine::Pipeline(m) => {
                    if m.trap_redirect() {
                        // Lo que estaba en vuelo se ha anulado sin llegar a ejecutarse.
                        self.pending.clear();
                    }
                    if let Some(hit) = m.issued().filter(|(_, pc)| self.breakpoints.contains(pc)) {
                        self.pending.push_back(hit);
                    }
                }
            }
            if self.arch().ebreak {
                return StopReason::Ebreak;
            }
            if burst.stop_on_frame_commit && self.arch().sys.soc.frames() != frames {
                return StopReason::FrameCommit;
            }
        }
    }

    fn ready_breakpoint(&mut self) -> Option<u32> {
        let &(id, pc) = self.pending.front()?;
        if let Engine::Pipeline(m) = &self.engine {
            // Normalmente se detiene al terminar ID. Si algo anterior todavía puede anular la
            // instrucción, se espera hasta el último momento antes de MEM.
            let doubtful = m.may_stop_before(id) || m.arch.csrs.interruptible();
            if doubtful && !m.about_to_run(id) {
                return None;
            }
        }
        self.pending.pop_front();
        Some(pc)
    }

    /// Aplica una entrada externa (botones, UART, interruptores) entre dos ticks.
    ///
    /// Queda registrada en el historial: volver a un punto posterior la conserva.
    pub fn with_soc<T>(&mut self, f: impl FnOnce(&mut Soc) -> T) -> T {
        let out = f(&mut self.engine.arch_mut().sys.soc);
        self.history.mark(self.tick, &self.engine);
        out
    }

    /// Vuelca las cachés a RAM (para comparar el estado final de la memoria).
    pub fn flush_caches(&mut self) {
        self.engine.arch_mut().sys.flush();
    }

    pub fn metrics(&self) -> Metrics {
        match &self.engine {
            Engine::Pipeline(m) => m.metrics(),
            Engine::Single(m) => Metrics {
                cycles: m.arch.cycle,
                instructions_retired: m.arch.instret,
                icache_stalls: m.icache_stalls,
                dcache_stalls: m.dcache_stalls,
                traps_taken: m.arch.csrs.traps_taken,
                ..Default::default()
            }
            .finish(),
        }
    }

    /// Estado completo para la interfaz.
    pub fn view(&self) -> StateView {
        let arch = self.arch();
        let (pc, pipeline, last) = match &self.engine {
            Engine::Pipeline(m) => (m.fetch_pc(), Some(m.view(&self.symbols)), None),
            Engine::Single(m) => (
                m.pc,
                None,
                m.last.map(|e| ExecutedView {
                    pc: e.pc,
                    raw: e.raw,
                    text: disassemble_at(e.raw, e.pc, &self.symbols),
                    stall_cycles: e.stall_cycles,
                }),
            ),
        };
        StateView {
            config: self.config.clone(),
            tick: self.tick,
            cycle: arch.cycle,
            can_step_back: self.tick - self.history.oldest(self.tick),
            pc,
            registers: arch.regs,
            register_write: arch.reg_write,
            halt: arch.halt.map(HaltView::from),
            ebreak: arch.ebreak,
            metrics: self.metrics(),
            pipeline,
            last_instruction: last,
            l1i: arch.sys.l1i().map(|c| c.view()),
            l1d: arch.sys.l1d().map(|c| c.view()),
            l2: arch.sys.l2().map(|c| c.view()),
            amat: arch.sys.amat(),
            console: ConsoleView {
                text: arch.console.text(),
                truncated: arch.console.truncated(),
            },
            recent_writes: arch.sys.recent_writes().copied().collect(),
            breakpoints: self.breakpoints.iter().copied().collect(),
            soc: self.soc_state(),
        }
    }

    /// Periféricos, CSR de modo máquina y resumen de L2.
    pub fn soc_state(&self) -> SocState {
        let arch = self.arch();
        let pending = arch.sys.soc.pending_interrupts();
        SocState {
            devices: arch.sys.soc.view(),
            m_csrs: arch.csrs.view(arch.mscratch, pending),
            traps_taken: arch.csrs.traps_taken,
            l2_cache: arch.sys.l2().map(|c| c.summary()),
        }
    }

    pub fn segments(&self) -> &[Segment] {
        self.arch().sys.ram.segments()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecutedView {
    pub pc: u32,
    pub raw: u32,
    pub text: String,
    pub stall_cycles: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct HaltView {
    #[serde(flatten)]
    pub halt: Halt,
    pub message: String,
}

impl From<Halt> for HaltView {
    fn from(halt: Halt) -> Self {
        HaltView {
            message: halt.to_string(),
            halt,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ConsoleView {
    pub text: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SocState {
    #[serde(flatten)]
    pub devices: SocView,
    pub m_csrs: MachineView,
    pub traps_taken: u64,
    /// Nulo si L2 está desactivada.
    pub l2_cache: Option<L2Summary>,
}

/// Instantánea serializable de la máquina.
#[derive(Clone, Debug, Serialize)]
pub struct StateView {
    pub config: SimConfig,
    pub tick: u64,
    pub cycle: u64,
    /// Pasos atrás disponibles.
    pub can_step_back: u64,
    /// Siguiente instrucción (monociclo) o dirección en IF (pipeline).
    pub pc: u32,
    pub registers: [u32; 32],
    /// Registro escrito en el último tick.
    pub register_write: Option<RegWrite>,
    pub halt: Option<HaltView>,
    pub ebreak: bool,
    pub metrics: Metrics,
    pub pipeline: Option<PipelineView>,
    pub last_instruction: Option<ExecutedView>,
    pub l1i: Option<CacheView>,
    pub l1d: Option<CacheView>,
    pub l2: Option<L2View>,
    pub amat: Amat,
    pub console: ConsoleView,
    pub recent_writes: Vec<WriteRecord>,
    pub breakpoints: Vec<u32>,
    /// Periféricos y modo máquina.
    pub soc: SocState,
}
