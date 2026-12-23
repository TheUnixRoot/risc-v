//! Pipeline clásico de 5 etapas simulado ciclo a ciclo.
//!
//! En cada tick las etapas se evalúan de WB a IF a partir de los registros intermedios del
//! ciclo anterior, así que cada una ve exactamente lo que vería el hardware:
//!
//! - El banco de registros se escribe en la primera mitad del ciclo y se lee en la segunda.
//! - Las excepciones viajan con su instrucción y se toman en WB; `ECALL`, `MRET`, `WFI` y las
//!   CSR también se ejecutan en WB. Son precisas y lo especulativo nunca tiene efectos
//!   arquitectónicos.
//! - Las interrupciones se aceptan entre la instrucción que se retira en WB y la siguiente. WB se
//!   evalúa antes que MEM, así que lo anulado aún no ha tocado memoria ni periféricos; si MEM
//!   tiene un acceso a medias, la interrupción espera a que termine.
//! - Los saltos se resuelven en EX: un fallo de predicción anula IF e ID (2 ciclos).
//! - Un fallo de L1D congela IF-MEM; uno de L1I solo retiene IF.
//! - Una dirección inválida se detecta al buscarla, pero solo importa si llega a WB.

use crate::config::{PredictorKind, SimConfig};
use crate::disasm::{disassemble_at, SymbolMap};
use crate::isa::{decode, execute, extend_load, Instr, Op};
use crate::machine::{Arch, Trap};
use crate::memory::AccessKind;
use crate::metrics::{BubbleCause, Metrics};
use crate::predictor::{Predictor, PredictorEntry};
use crate::program::Program;
use serde::Serialize;
use std::collections::VecDeque;

/// Ciclos que abarca el diagrama espacio-tiempo.
pub const GANTT_WINDOW: u64 = 60;

/// Contenido de un registro intermedio.
#[derive(Clone, Copy, Debug)]
enum Slot<T> {
    Bubble(BubbleCause),
    Valid(T),
}

/// Identidad de una instrucción en vuelo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tag {
    /// Número de orden dinámico.
    id: u64,
    pc: u32,
    /// `None` si la búsqueda falló y no hay palabra que decodificar.
    raw: Option<u32>,
}

#[derive(Clone, Copy, Debug)]
struct IfId {
    tag: Tag,
    predicted_next: u32,
    trap: Option<Trap>,
    /// Ya se contó su riesgo de datos.
    hazard_seen: bool,
}

#[derive(Clone, Copy, Debug)]
struct IdEx {
    tag: Tag,
    instr: Option<Instr>,
    a: u32,
    b: u32,
    predicted_next: u32,
    trap: Option<Trap>,
}

#[derive(Clone, Copy, Debug)]
struct ExMem {
    tag: Tag,
    instr: Option<Instr>,
    /// Resultado de la ALU o dirección efectiva.
    result: u32,
    store_value: u32,
    taken: bool,
    /// En los saltos condicionales, si la predicción falló.
    mispredicted: Option<bool>,
    trap: Option<Trap>,
    /// Dirección de la siguiente instrucción en orden de programa.
    next_pc: u32,
    /// Acceso a memoria en curso: `(ciclos restantes, dato)`.
    pending: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug)]
struct MemWb {
    tag: Tag,
    instr: Option<Instr>,
    /// Valor para `rd`, u operando de la CSR.
    value: u32,
    next_pc: u32,
    mispredicted: Option<bool>,
    trap: Option<Trap>,
}

/// Desenlace de WB.
enum Retired {
    /// Sigue el flujo normal, con el valor disponible para adelantar.
    Next(WbForward),
    /// Hay que vaciar el pipeline y continuar en esta dirección.
    Redirect(u32),
    /// `WFI` espera una interrupción.
    Waiting,
    Halted,
}

#[derive(Clone, Copy, Debug)]
enum Fetch {
    /// Aún no se ha accedido a memoria para el `pc` actual.
    Idle,
    Waiting {
        tag: Tag,
        remaining: u32,
    },
    Ready {
        tag: Tag,
        trap: Option<Trap>,
    },
    /// Tras una búsqueda inválida no se busca más hasta una redirección.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Stage {
    IF,
    ID,
    EX,
    MEM,
    WB,
}

/// Qué hizo una instrucción durante un ciclo. Muestra el nombre de la etapa en el ciclo en que
/// la completa; mientras está retenida muestra el motivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum CellState {
    IF,
    ID,
    EX,
    MEM,
    WB,
    #[serde(rename = "STALL_DATA")]
    StallData,
    #[serde(rename = "STALL_CACHE")]
    StallCache,
    #[serde(rename = "FLUSH")]
    Flush,
    /// Detenida porque `WFI` espera una interrupción.
    #[serde(rename = "WAIT")]
    Wait,
}

impl From<Stage> for CellState {
    fn from(s: Stage) -> Self {
        match s {
            Stage::IF => CellState::IF,
            Stage::ID => CellState::ID,
            Stage::EX => CellState::EX,
            Stage::MEM => CellState::MEM,
            Stage::WB => CellState::WB,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ForwardKind {
    /// Desde EX/MEM.
    #[serde(rename = "EX_EX")]
    ExEx,
    /// Desde MEM/WB.
    #[serde(rename = "MEM_EX")]
    MemEx,
}

/// Ruta de adelantamiento usada en el último ciclo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Forward {
    pub kind: ForwardKind,
    /// Operando de la ALU que la recibe: 1 (`rs1`) o 2 (`rs2`).
    pub operand: u8,
    pub reg: u8,
    pub value: u32,
    pub from_pc: u32,
    pub to_pc: u32,
}

/// Parada de ID por un riesgo de datos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DataStall {
    pub reg: u8,
    pub producer_pc: u32,
    pub consumer_pc: u32,
    pub load_use: bool,
}

/// Cambio de rumbo de la búsqueda.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Redirect {
    /// Etapa que lo ordena: ID (predicción), EX (resolución) o WB (trap o `MRET`).
    pub stage: Stage,
    pub pc: u32,
    pub target: u32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ExDetail {
    pub a: u32,
    pub b: u32,
    pub result: u32,
    pub taken: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct MemDetail {
    pub address: u32,
    pub store: bool,
    pub value: u32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct WbDetail {
    pub reg: u8,
    pub value: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Occupant {
    Empty(BubbleCause),
    Instr(Tag, CellState),
}

/// Lo ocurrido en el último ciclo.
#[derive(Clone)]
struct Trace {
    /// IF, ID, EX, MEM, WB.
    stages: [Occupant; 5],
    forwards: Vec<Forward>,
    data_stall: Option<DataStall>,
    redirect: Option<Redirect>,
    ex: Option<ExDetail>,
    mem: Option<MemDetail>,
    wb: Option<WbDetail>,
}

impl Trace {
    fn empty() -> Self {
        Trace {
            stages: [Occupant::Empty(BubbleCause::Startup); 5],
            forwards: Vec::new(),
            data_stall: None,
            redirect: None,
            ex: None,
            mem: None,
            wb: None,
        }
    }
    fn set(&mut self, stage: Stage, tag: Tag, state: CellState) {
        self.stages[stage as usize] = Occupant::Instr(tag, state);
    }
    fn bubble(&mut self, stage: Stage, cause: BubbleCause) {
        self.stages[stage as usize] = Occupant::Empty(cause);
    }
}

#[derive(Clone)]
struct Row {
    tag: Tag,
    start: u64,
    cells: Vec<CellState>,
}

#[derive(Clone)]
pub struct Pipeline {
    pub arch: Arch,
    pc: u32,
    fetch: Fetch,
    if_id: Slot<IfId>,
    id_ex: Slot<IdEx>,
    ex_mem: Slot<ExMem>,
    mem_wb: Slot<MemWb>,
    predictor: Predictor,
    forwarding: bool,
    metrics: Metrics,
    next_id: u64,
    trace: Trace,
    rows: VecDeque<Row>,
    /// Instrucción que ha pasado de ID a EX en el último tick: `(id, pc)`.
    issued: Option<(u64, u32)>,
    /// Siguiente instrucción en orden de programa tras la última retirada.
    commit_pc: u32,
    /// Anotar el diagrama espacio-tiempo.
    gantt_on: bool,
}

/// Valor disponible para adelantar desde WB.
type WbForward = Option<(u8, u32, u32)>;

impl Pipeline {
    pub fn new(program: &Program, cfg: &SimConfig) -> Self {
        Pipeline {
            arch: Arch::new(program, cfg),
            pc: program.entry,
            fetch: Fetch::Idle,
            if_id: Slot::Bubble(BubbleCause::Startup),
            id_ex: Slot::Bubble(BubbleCause::Startup),
            ex_mem: Slot::Bubble(BubbleCause::Startup),
            mem_wb: Slot::Bubble(BubbleCause::Startup),
            predictor: Predictor::new(cfg.branch_predictor),
            forwarding: cfg.forwarding,
            metrics: Metrics::default(),
            next_id: 0,
            trace: Trace::empty(),
            rows: VecDeque::new(),
            issued: None,
            commit_pc: program.entry,
            gantt_on: true,
        }
    }

    /// `pc` de la etapa IF.
    pub fn fetch_pc(&self) -> u32 {
        self.pc
    }

    /// Instrucción emitida a EX en el último tick. Ya no es especulativa respecto a saltos.
    pub fn issued(&self) -> Option<(u64, u32)> {
        self.issued
    }

    /// Activa o desactiva el diagrama espacio-tiempo. Al desactivarlo se borra: retomarlo con
    /// filas antiguas dejaría huecos.
    pub fn set_gantt(&mut self, on: bool) {
        self.gantt_on = on;
        if !on {
            self.rows.clear();
        }
    }

    /// En el último tick se vació el pipeline por un trap, una interrupción o `MRET`.
    pub fn trap_redirect(&self) -> bool {
        self.trace.redirect.is_some_and(|r| r.stage == Stage::WB)
    }

    /// ¿Puede una instrucción anterior a `id` detener el programa antes de que esta se ejecute?
    ///
    /// Cuentan las que ya traen una excepción, los accesos a memoria que van a fallar y las de
    /// sistema, cuyo efecto no se conoce hasta WB.
    pub fn may_stop_before(&self, id: u64) -> bool {
        let system = |i: Option<Instr>| i.is_some_and(|i| i.op.is_system());
        let in_mem = matches!(&self.ex_mem, Slot::Valid(m) if m.tag.id < id
            && (m.trap.is_some() || system(m.instr) || self.will_fault(m)));
        let in_wb = matches!(&self.mem_wb, Slot::Valid(w) if w.tag.id < id
            && (w.trap.is_some() || system(w.instr)));
        in_mem || in_wb
    }

    /// Con `id` recién salida de EX: ¿empezará MEM en el próximo tick, sin que la anule ni la
    /// detenga nada anterior?
    ///
    /// El efecto de una instrucción de sistema o de una interrupción no se conoce hasta WB, el
    /// mismo tick en el que `id` haría MEM, así que se prueba en una copia.
    pub fn about_to_run(&self, id: u64) -> bool {
        let is = |tag: &Tag| tag.id == id;
        if !matches!(&self.ex_mem, Slot::Valid(m) if is(&m.tag)) {
            // Si tampoco está en ID/EX ya ha pasado por MEM, en el mismo tick que un EBREAK.
            return !matches!(&self.id_ex, Slot::Valid(e) if is(&e.tag));
        }
        let wfi = |w: &MemWb| w.instr.is_some_and(|i| i.op == Op::Wfi);
        if matches!(&self.mem_wb, Slot::Valid(w) if wfi(w)) && self.arch.must_wait() {
            return false;
        }
        let mut probe = self.clone();
        probe.tick();
        !probe.trap_redirect() && probe.arch.halt.is_none() && !probe.arch.ebreak
    }

    fn will_fault(&self, m: &ExMem) -> bool {
        m.instr
            .filter(|i| i.op.access_width() > 0)
            .is_some_and(|i| {
                let kind = if i.op.is_store() {
                    AccessKind::Store
                } else {
                    AccessKind::Load
                };
                let sys = &self.arch.sys;
                sys.check(m.result, i.op.access_width(), kind).is_err()
            })
    }

    pub fn metrics(&self) -> Metrics {
        let mut m = self.metrics;
        m.cycles = self.arch.cycle;
        m.instructions_retired = self.arch.instret;
        m.traps_taken = self.arch.csrs.traps_taken;
        m.finish()
    }

    /// Avanza un ciclo. No hace nada si el programa ha terminado.
    pub fn tick(&mut self) {
        if self.arch.halt.is_some() {
            return;
        }
        self.arch.sys.soc.now = self.arch.cycle;
        self.arch.cycle += 1;
        self.arch.reg_write = None;
        self.arch.ebreak = false;
        self.issued = None;
        self.trace = Trace::empty();

        let from_pc = self.commit_pc;
        match self.write_back() {
            Retired::Halted => {
                self.trace_held(CellState::Flush);
            }
            Retired::Waiting => {
                self.trace_held(CellState::Wait);
            }
            Retired::Redirect(target) => self.flush(from_pc, target),
            Retired::Next(wb_forward) => match self.interrupt() {
                Some(target) => self.flush(self.commit_pc, target),
                None => match self.memory() {
                    Some(done) => {
                        // El orden importa: EX lee EX/MEM antes de que se sobrescriba.
                        let (ex_out, redirect) = self.execute(wb_forward);
                        self.mem_wb = done;
                        self.ex_mem = ex_out;
                        self.advance_fetch();
                        self.decode_and_fetch(redirect);
                    }
                    None => self.freeze(wb_forward),
                },
            },
        }
        if self.gantt_on {
            self.record_gantt();
        }
        self.arch.sys.soc.now = self.arch.cycle;
    }

    // --- WB ---------------------------------------------------------------

    fn write_back(&mut self) -> Retired {
        let w = match self.mem_wb {
            Slot::Bubble(cause) => {
                self.metrics.cpi_stack.add(cause);
                self.trace.bubble(Stage::WB, cause);
                return Retired::Next(None);
            }
            Slot::Valid(w) => w,
        };
        let op = w.instr.filter(|_| w.trap.is_none()).map(|i| i.op);
        if op == Some(Op::Wfi) && self.arch.must_wait() {
            self.metrics.cpi_stack.add(BubbleCause::Idle);
            self.trace.set(Stage::WB, w.tag, CellState::Wait);
            return Retired::Waiting;
        }
        self.trace.set(Stage::WB, w.tag, CellState::WB);
        let elapsed = self.arch.cycle - 1;
        let result = match (w.trap, w.instr) {
            (Some(trap), _) => Err(trap),
            (None, Some(i)) if i.op.is_system() => self.arch.commit_system(&i, w.value, elapsed),
            _ => Ok(Some(w.value)),
        };
        let value = match result {
            Ok(v) => v,
            Err(trap) => {
                let raw = w.tag.raw.unwrap_or(0);
                return match self.arch.take_trap(w.tag.pc, raw, trap) {
                    Some(handler) => {
                        self.metrics.cpi_stack.add(BubbleCause::Trap);
                        Retired::Redirect(handler)
                    }
                    None => Retired::Halted,
                };
            }
        };
        self.arch.instret += 1;
        if self.arch.halt.is_some() {
            return Retired::Halted;
        }
        if op == Some(Op::Mret) {
            return Retired::Redirect(self.arch.csrs.leave());
        }
        self.commit_pc = w.next_pc;
        // Al retirarse y no en EX: un salto anulado por una excepción anterior no cuenta.
        if let Some(missed) = w.mispredicted {
            self.metrics.branch_total += 1;
            self.metrics.branch_mispredictions += missed as u64;
        }
        Retired::Next(w.instr.and_then(|i| i.dest()).map(|rd| {
            if let Some(v) = value {
                self.arch.write_reg(rd, v);
                self.trace.wb = Some(WbDetail { reg: rd, value: v });
            }
            (rd, self.arch.regs[rd as usize], w.tag.pc)
        }))
    }

    /// Acepta una interrupción antes de la instrucción `commit_pc`, si MEM no ha empezado ya un
    /// acceso que no se puede deshacer.
    fn interrupt(&mut self) -> Option<u32> {
        match &self.ex_mem {
            Slot::Valid(ExMem {
                pending: Some(_), ..
            }) => None,
            _ => self.arch.take_interrupt(self.commit_pc),
        }
    }

    /// Anula todo lo que hay detrás de WB y continúa en `target`, donde aún puede entrar una
    /// interrupción (por ejemplo, la que esperaba a que `MRET` las habilitase).
    fn flush(&mut self, from_pc: u32, target: u32) {
        let target = self.arch.take_interrupt(target).unwrap_or(target);
        self.commit_pc = target;
        // IF ya estaba buscando en este ciclo, como cuando redirige EX.
        self.advance_fetch();
        self.metrics.flushes += self.trace_held(CellState::Flush);
        self.trace.redirect = Some(Redirect {
            stage: Stage::WB,
            pc: from_pc,
            target,
        });
        self.mem_wb = Slot::Bubble(BubbleCause::Trap);
        self.ex_mem = Slot::Bubble(BubbleCause::Trap);
        self.id_ex = Slot::Bubble(BubbleCause::Trap);
        self.if_id = Slot::Bubble(BubbleCause::Trap);
        self.fetch = Fetch::Idle;
        self.pc = target;
    }

    // --- MEM --------------------------------------------------------------

    /// Devuelve el contenido del próximo MEM/WB, o `None` si el acceso no ha terminado.
    fn memory(&mut self) -> Option<Slot<MemWb>> {
        let cycle = self.arch.cycle;
        let m = match &mut self.ex_mem {
            Slot::Bubble(cause) => {
                self.trace.bubble(Stage::MEM, *cause);
                return Some(Slot::Bubble(*cause));
            }
            Slot::Valid(m) => m,
        };
        let mut out = MemWb {
            tag: m.tag,
            instr: m.instr,
            value: m.result,
            next_pc: m.next_pc,
            mispredicted: m.mispredicted,
            trap: m.trap,
        };
        let access = m
            .instr
            .filter(|i| m.trap.is_none() && i.op.access_width() > 0);
        if let Some(i) = access {
            let width = i.op.access_width();
            let started = match m.pending {
                Some((left, v)) => Ok((v, left - 1)),
                None if i.op.is_load() => self
                    .arch
                    .sys
                    .load(m.result, width, cycle)
                    .map(|(v, s)| (extend_load(i.op, v), s)),
                None => self
                    .arch
                    .sys
                    .store(m.result, width, m.store_value, cycle)
                    .map(|s| (m.store_value, s)),
            };
            match started {
                Err(fault) => out.trap = Some(Trap::Memory(fault)),
                Ok((value, left)) => {
                    self.trace.mem = Some(MemDetail {
                        address: m.result,
                        store: i.op.is_store(),
                        value,
                    });
                    if left > 0 {
                        m.pending = Some((left, value));
                        self.trace.set(Stage::MEM, m.tag, CellState::StallCache);
                        return None;
                    }
                    out.value = value;
                }
            }
        }
        self.trace.set(Stage::MEM, m.tag, CellState::MEM);
        Some(Slot::Valid(out))
    }

    /// Ciclo de espera por L1D: IF, ID, EX y MEM se quedan donde están.
    fn freeze(&mut self, wb_forward: WbForward) {
        self.metrics.dcache_stalls += 1;
        self.mem_wb = Slot::Bubble(BubbleCause::CacheD);

        // La instrucción de WB se va: EX debe capturar ahora su resultado o lo perdería.
        if self.forwarding {
            if let (Slot::Valid(e), Some((rd, value, from_pc))) = (&mut self.id_ex, wb_forward) {
                let newer = matches!(&self.ex_mem, Slot::Valid(m)
                    if m.instr.and_then(|i| i.dest()) == Some(rd));
                let sources = e.instr.map_or([None, None], |i| i.sources());
                for (k, src) in sources.into_iter().enumerate() {
                    if src == Some(rd) && !newer {
                        *(if k == 0 { &mut e.a } else { &mut e.b }) = value;
                        self.metrics.forwarding_events += 1;
                        self.trace.forwards.push(Forward {
                            kind: ForwardKind::MemEx,
                            operand: k as u8 + 1,
                            reg: rd,
                            value,
                            from_pc,
                            to_pc: e.tag.pc,
                        });
                    }
                }
            }
        }

        match &self.id_ex {
            Slot::Valid(e) => self.trace.set(Stage::EX, e.tag, CellState::StallCache),
            Slot::Bubble(c) => self.trace.bubble(Stage::EX, *c),
        }
        match &self.if_id {
            Slot::Valid(d) => self.trace.set(Stage::ID, d.tag, CellState::StallCache),
            Slot::Bubble(c) => self.trace.bubble(Stage::ID, *c),
        }
        self.advance_fetch();
        self.trace_fetch(CellState::StallCache);
    }

    // --- EX ---------------------------------------------------------------

    fn execute(&mut self, wb: WbForward) -> (Slot<ExMem>, Option<u32>) {
        let e = match self.id_ex {
            Slot::Bubble(cause) => {
                self.trace.bubble(Stage::EX, cause);
                return (Slot::Bubble(cause), None);
            }
            Slot::Valid(e) => e,
        };
        self.trace.set(Stage::EX, e.tag, CellState::EX);
        let mut out = ExMem {
            tag: e.tag,
            instr: e.instr,
            result: 0,
            store_value: 0,
            taken: false,
            mispredicted: None,
            trap: e.trap,
            next_pc: 0,
            pending: None,
        };
        let Some(i) = e.instr.filter(|_| e.trap.is_none()) else {
            return (Slot::Valid(out), None);
        };

        let [s1, s2] = i.sources();
        let a = self.operand(s1, e.a, 1, wb, e.tag.pc);
        let b = self.operand(s2, e.b, 2, wb, e.tag.pc);
        let r = execute(&i, e.tag.pc, a, b);
        out.result = r.result;
        out.store_value = b;
        out.taken = r.taken;
        out.next_pc = r.next_pc;
        let uses_imm = !matches!(i.op.format(), crate::isa::Format::R | crate::isa::Format::B);
        self.trace.ex = Some(ExDetail {
            a,
            b: if uses_imm { i.imm as u32 } else { b },
            result: r.result,
            taken: r.taken,
        });
        if r.taken && r.next_pc % 4 != 0 {
            out.trap = Some(Trap::MisalignedTarget { target: r.next_pc });
            return (Slot::Valid(out), None);
        }

        let missed = r.next_pc != e.predicted_next;
        if i.op.is_branch() {
            out.mispredicted = Some(missed);
        }
        if i.op.is_branch() || i.op.is_jump() {
            self.predictor.update(e.tag.pc, &i, r.taken, r.next_pc);
        }
        if missed {
            self.metrics.control_hazards += 1;
            self.trace.redirect = Some(Redirect {
                stage: Stage::EX,
                pc: e.tag.pc,
                target: r.next_pc,
            });
        }
        (Slot::Valid(out), missed.then_some(r.next_pc))
    }

    /// Selecciona el operando: adelantado desde EX/MEM, desde MEM/WB, o el leído en ID.
    fn operand(&mut self, src: Option<u8>, latched: u32, n: u8, wb: WbForward, to_pc: u32) -> u32 {
        let Some(reg) = src.filter(|_| self.forwarding) else {
            return latched;
        };
        let from_ex = match &self.ex_mem {
            Slot::Valid(m) if m.instr.and_then(|i| i.dest()) == Some(reg) => {
                Some((ForwardKind::ExEx, m.result, m.tag.pc))
            }
            _ => None,
        };
        let from_wb = wb
            .filter(|(rd, ..)| *rd == reg)
            .map(|(_, v, pc)| (ForwardKind::MemEx, v, pc));
        match from_ex.or(from_wb) {
            None => latched,
            Some((kind, value, from_pc)) => {
                self.metrics.forwarding_events += 1;
                self.trace.forwards.push(Forward {
                    kind,
                    operand: n,
                    reg,
                    value,
                    from_pc,
                    to_pc,
                });
                value
            }
        }
    }

    // --- ID e IF ----------------------------------------------------------

    /// Productor en vuelo del que depende `i`: `(registro, pc, bloquea, es_carga)`.
    ///
    /// Se llama cuando EX/MEM ya contiene la instrucción que ha ejecutado EX en este ciclo y
    /// MEM/WB la que ha pasado por MEM.
    fn hazard(&self, i: &Instr) -> Option<(u8, u32, bool, bool)> {
        let in_ex = match &self.ex_mem {
            Slot::Valid(m) => m.instr.map(|p| (p, m.tag.pc)),
            Slot::Bubble(_) => None,
        };
        let in_mem = match &self.mem_wb {
            Slot::Valid(w) => w.instr.map(|p| (p, w.tag.pc)),
            Slot::Bubble(_) => None,
        };
        let mut found: Option<(u8, u32, bool, bool)> = None;
        for reg in i.sources().into_iter().flatten() {
            // El productor más reciente es el que cuenta.
            let ex = in_ex.filter(|(p, _)| p.dest() == Some(reg));
            let mem = in_mem.filter(|(p, _)| p.dest() == Some(reg));
            let (p, pc) = match ex.or(mem) {
                Some(x) => x,
                None => continue,
            };
            // Cargas, ECALL y CSR no tienen el resultado al salir de EX.
            let late = ex.is_some() && (p.op.is_load() || p.op.is_system());
            let blocks = !self.forwarding || late;
            // Si bloquean los dos, manda el que está en EX: es el que fija la espera.
            if found.is_none_or(|(_, prev, stalls, _)| {
                blocks && (!stalls || in_ex.is_some_and(|(_, x)| x == pc && x != prev))
            }) {
                found = Some((reg, pc, blocks, ex.is_some() && p.op.is_load()));
            }
        }
        found
    }

    fn decode_and_fetch(&mut self, ex_redirect: Option<u32>) {
        if let Some(target) = ex_redirect {
            match &self.if_id {
                Slot::Valid(d) => {
                    self.metrics.flushes += 1;
                    self.trace.set(Stage::ID, d.tag, CellState::Flush);
                }
                Slot::Bubble(c) => self.trace.bubble(Stage::ID, *c),
            }
            self.id_ex = Slot::Bubble(BubbleCause::Control);
            self.squash_fetch(target);
            return;
        }

        let mut d = match self.if_id {
            Slot::Bubble(cause) => {
                self.trace.bubble(Stage::ID, cause);
                self.id_ex = Slot::Bubble(cause);
                self.deliver_fetch();
                return;
            }
            Slot::Valid(d) => d,
        };

        let instr = d.tag.raw.filter(|_| d.trap.is_none()).and_then(decode);
        let trap = match (d.trap, instr, d.tag.raw) {
            (None, None, Some(raw)) => Some(Trap::IllegalInstruction { raw }),
            (trap, ..) => trap,
        };

        if let Some((reg, producer_pc, blocks, load_use)) = instr.and_then(|i| self.hazard(&i)) {
            self.metrics.data_hazards += !d.hazard_seen as u64;
            d.hazard_seen = true;
            if blocks {
                self.metrics.data_stalls += 1;
                self.metrics.load_use_stalls += load_use as u64;
                self.trace.data_stall = Some(DataStall {
                    reg,
                    producer_pc,
                    consumer_pc: d.tag.pc,
                    load_use,
                });
                self.trace.set(Stage::ID, d.tag, CellState::StallData);
                self.trace_fetch(CellState::StallData);
                self.if_id = Slot::Valid(d);
                self.id_ex = Slot::Bubble(BubbleCause::Data);
                return;
            }
        }

        self.trace.set(Stage::ID, d.tag, CellState::ID);
        let predicted = instr.and_then(|i| self.predictor.at_decode(d.tag.pc, &i));
        let regs = &self.arch.regs;
        self.id_ex = Slot::Valid(IdEx {
            tag: d.tag,
            instr,
            a: instr.map_or(0, |i| regs[i.rs1 as usize]),
            b: instr.map_or(0, |i| regs[i.rs2 as usize]),
            predicted_next: predicted.unwrap_or(d.predicted_next),
            trap,
        });
        self.issued = Some((d.tag.id, d.tag.pc));
        match predicted.filter(|t| *t != d.predicted_next) {
            Some(target) => {
                self.metrics.control_hazards += 1;
                self.trace.redirect = Some(Redirect {
                    stage: Stage::ID,
                    pc: d.tag.pc,
                    target,
                });
                self.squash_fetch(target);
            }
            None => self.deliver_fetch(),
        }
    }

    /// Progreso de IF: inicia el acceso o descuenta un ciclo de espera.
    fn advance_fetch(&mut self) {
        self.fetch = match self.fetch {
            Fetch::Idle => {
                let mut tag = Tag {
                    id: self.next_id,
                    pc: self.pc,
                    raw: None,
                };
                self.next_id += 1;
                match self.arch.fetch(self.pc) {
                    Err(trap) => Fetch::Ready {
                        tag,
                        trap: Some(trap),
                    },
                    Ok((word, stall)) => {
                        tag.raw = Some(word);
                        if stall == 0 {
                            Fetch::Ready { tag, trap: None }
                        } else {
                            Fetch::Waiting {
                                tag,
                                remaining: stall,
                            }
                        }
                    }
                }
            }
            Fetch::Waiting { tag, remaining: 1 } => Fetch::Ready { tag, trap: None },
            Fetch::Waiting { tag, remaining } => Fetch::Waiting {
                tag,
                remaining: remaining - 1,
            },
            done => done,
        };
        if matches!(self.fetch, Fetch::Waiting { .. }) {
            self.metrics.icache_stalls += 1;
        }
    }

    /// Anota IF; `held` es el motivo por el que se retiene una búsqueda ya completada.
    fn trace_fetch(&mut self, held: CellState) {
        match self.fetch {
            Fetch::Waiting { tag, .. } => self.trace.set(Stage::IF, tag, CellState::StallCache),
            Fetch::Ready { tag, .. } => self.trace.set(Stage::IF, tag, held),
            Fetch::Idle | Fetch::Stopped => self.trace.bubble(Stage::IF, BubbleCause::Control),
        }
    }

    /// Entrega a ID la instrucción buscada, si ya está disponible.
    fn deliver_fetch(&mut self) {
        self.trace_fetch(CellState::IF);
        self.if_id = match self.fetch {
            Fetch::Ready { tag, trap } => {
                let next = self
                    .predictor
                    .at_fetch(tag.pc)
                    .unwrap_or(tag.pc.wrapping_add(4));
                self.fetch = if trap.is_some() {
                    Fetch::Stopped
                } else {
                    self.pc = next;
                    Fetch::Idle
                };
                Slot::Valid(IfId {
                    tag,
                    predicted_next: next,
                    trap,
                    hazard_seen: false,
                })
            }
            Fetch::Waiting { .. } => Slot::Bubble(BubbleCause::CacheI),
            Fetch::Idle | Fetch::Stopped => Slot::Bubble(BubbleCause::Control),
        };
    }

    /// Anula la búsqueda en curso y la dirige a `target`.
    fn squash_fetch(&mut self, target: u32) {
        self.trace_fetch(CellState::Flush);
        if let Fetch::Waiting { tag, .. } | Fetch::Ready { tag, .. } = self.fetch {
            self.metrics.flushes += 1;
            self.trace.set(Stage::IF, tag, CellState::Flush);
        }
        self.fetch = Fetch::Idle;
        self.pc = target;
        self.if_id = Slot::Bubble(BubbleCause::Control);
    }

    // --- Traza --------------------------------------------------------------

    /// WB ha impedido que avancen las etapas anteriores: anota en ellas `state` (anuladas o a la
    /// espera). Devuelve cuántas instrucciones hay.
    fn trace_held(&mut self, state: CellState) -> u64 {
        let mut held = 0;
        let mut mark = |stage, tag: Result<Tag, BubbleCause>| match tag {
            Ok(t) => {
                held += 1;
                self.trace.set(stage, t, state);
            }
            Err(cause) => self.trace.bubble(stage, cause),
        };
        fn tag_of<T>(s: &Slot<T>, get: impl Fn(&T) -> Tag) -> Result<Tag, BubbleCause> {
            match s {
                Slot::Valid(x) => Ok(get(x)),
                Slot::Bubble(cause) => Err(*cause),
            }
        }
        mark(Stage::MEM, tag_of(&self.ex_mem, |s| s.tag));
        mark(Stage::EX, tag_of(&self.id_ex, |s| s.tag));
        mark(Stage::ID, tag_of(&self.if_id, |s| s.tag));
        let fetching = match self.fetch {
            Fetch::Waiting { tag, .. } | Fetch::Ready { tag, .. } => Ok(tag),
            Fetch::Idle | Fetch::Stopped => Err(BubbleCause::Control),
        };
        mark(Stage::IF, fetching);
        held
    }

    fn record_gantt(&mut self) {
        let cycle = self.arch.cycle;
        // De WB a IF: las instrucciones quedan en orden de programa.
        for s in self.trace.stages.iter().rev() {
            let Occupant::Instr(tag, state) = *s else {
                continue;
            };
            match self.rows.iter_mut().rev().find(|r| r.tag.id == tag.id) {
                Some(row) => {
                    row.cells.push(state);
                    // Una espera larga (WFI) no puede acumular celdas fuera de la ventana.
                    if row.cells.len() as u64 >= 2 * GANTT_WINDOW {
                        row.cells.drain(..GANTT_WINDOW as usize);
                        row.start += GANTT_WINDOW;
                    }
                }
                None => self.rows.push_back(Row {
                    tag,
                    start: cycle,
                    cells: vec![state],
                }),
            }
        }
        let first = cycle.saturating_sub(GANTT_WINDOW - 1);
        while self
            .rows
            .front()
            .is_some_and(|r| r.start + (r.cells.len() as u64) <= first)
        {
            self.rows.pop_front();
        }
    }
}

// ---------------------------------------------------------------------------
// Vistas serializables
// ---------------------------------------------------------------------------

/// Señales de control de una instrucción.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Control {
    pub reg_write: bool,
    pub mem_read: bool,
    pub mem_write: bool,
    pub mem_to_reg: bool,
    pub alu_src_imm: bool,
    pub branch: bool,
    pub jump: bool,
}

impl Control {
    fn of(i: Option<Instr>) -> Control {
        let Some(i) = i else {
            return Control::default();
        };
        use crate::isa::Format;
        Control {
            reg_write: i.dest().is_some(),
            mem_read: i.op.is_load(),
            mem_write: i.op.is_store(),
            mem_to_reg: i.op.is_load(),
            alu_src_imm: !matches!(i.op.format(), Format::R | Format::B | Format::Sys),
            branch: i.op.is_branch(),
            jump: i.op.is_jump(),
        }
    }
}

/// Instrucción o burbuja en una etapa durante el último ciclo.
#[derive(Clone, Debug, Serialize)]
pub struct StageView {
    pub stage: Stage,
    pub state: Option<CellState>,
    pub id: Option<u64>,
    pub pc: Option<u32>,
    pub raw: Option<u32>,
    pub text: Option<String>,
    pub bubble: Option<BubbleCause>,
}

/// Registro intermedio al final del ciclo. Los campos que no aplican son nulos.
#[derive(Clone, Debug, Serialize)]
pub struct LatchView {
    pub name: &'static str,
    pub valid: bool,
    pub bubble: Option<BubbleCause>,
    pub pc: Option<u32>,
    pub raw: Option<u32>,
    pub text: Option<String>,
    pub trap: Option<String>,
    pub rs1: Option<u8>,
    pub rs2: Option<u8>,
    pub rd: Option<u8>,
    pub imm: Option<i32>,
    pub rs1_value: Option<u32>,
    pub rs2_value: Option<u32>,
    pub alu_result: Option<u32>,
    pub store_value: Option<u32>,
    pub write_value: Option<u32>,
    pub predicted_next: Option<u32>,
    pub branch_taken: Option<bool>,
    pub control: Option<Control>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GanttRow {
    pub id: u64,
    pub pc: u32,
    pub text: String,
    /// Ciclo de la primera celda.
    pub start: u64,
    pub cells: Vec<CellState>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GanttView {
    pub first_cycle: u64,
    pub last_cycle: u64,
    pub rows: Vec<GanttRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PredictorView {
    pub kind: PredictorKind,
    pub entries: Vec<PredictorEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PipelineView {
    pub fetch_pc: u32,
    pub stages: Vec<StageView>,
    pub latches: Vec<LatchView>,
    pub forwards: Vec<Forward>,
    pub data_stall: Option<DataStall>,
    pub redirect: Option<Redirect>,
    pub ex: Option<ExDetail>,
    pub mem: Option<MemDetail>,
    pub wb: Option<WbDetail>,
    pub gantt: GanttView,
    pub predictor: PredictorView,
}

fn text(tag: &Tag, symbols: &SymbolMap) -> String {
    match tag.raw {
        Some(raw) => disassemble_at(raw, tag.pc, symbols),
        None => "(sin instrucción)".to_owned(),
    }
}

impl Pipeline {
    pub fn view(&self, symbols: &SymbolMap) -> PipelineView {
        const STAGES: [Stage; 5] = [Stage::IF, Stage::ID, Stage::EX, Stage::MEM, Stage::WB];
        let stages = STAGES
            .into_iter()
            .zip(&self.trace.stages)
            .map(|(stage, o)| match o {
                Occupant::Empty(cause) => StageView {
                    stage,
                    state: None,
                    id: None,
                    pc: None,
                    raw: None,
                    text: None,
                    bubble: Some(*cause),
                },
                Occupant::Instr(tag, state) => StageView {
                    stage,
                    state: Some(*state),
                    id: Some(tag.id),
                    pc: Some(tag.pc),
                    raw: tag.raw,
                    text: Some(text(tag, symbols)),
                    bubble: None,
                },
            })
            .collect();
        PipelineView {
            fetch_pc: self.pc,
            stages,
            latches: self.latches(symbols),
            forwards: self.trace.forwards.clone(),
            data_stall: self.trace.data_stall,
            redirect: self.trace.redirect,
            ex: self.trace.ex,
            mem: self.trace.mem,
            wb: self.trace.wb,
            gantt: self.gantt(symbols),
            predictor: PredictorView {
                kind: self.predictor.kind(),
                entries: self.predictor.entries(),
            },
        }
    }

    fn gantt(&self, symbols: &SymbolMap) -> GanttView {
        let last = self.arch.cycle;
        let first = last.saturating_sub(GANTT_WINDOW - 1).max(1);
        let rows = self
            .rows
            .iter()
            .filter(|r| r.start + r.cells.len() as u64 > first)
            .map(|r| {
                let skip = first.saturating_sub(r.start) as usize;
                GanttRow {
                    id: r.tag.id,
                    pc: r.tag.pc,
                    text: text(&r.tag, symbols),
                    start: r.start.max(first),
                    cells: r.cells[skip.min(r.cells.len())..].to_vec(),
                }
            })
            .collect();
        GanttView {
            first_cycle: first,
            last_cycle: last,
            rows,
        }
    }

    fn latches(&self, symbols: &SymbolMap) -> Vec<LatchView> {
        let empty = |name, bubble| LatchView {
            name,
            valid: false,
            bubble,
            pc: None,
            raw: None,
            text: None,
            trap: None,
            rs1: None,
            rs2: None,
            rd: None,
            imm: None,
            rs1_value: None,
            rs2_value: None,
            alu_result: None,
            store_value: None,
            write_value: None,
            predicted_next: None,
            branch_taken: None,
            control: None,
        };
        let valid = |name, tag: &Tag, trap: Option<Trap>, instr: Option<Instr>| {
            let sources = instr.map_or([None, None], |i| i.sources());
            LatchView {
                valid: true,
                pc: Some(tag.pc),
                raw: tag.raw,
                text: Some(text(tag, symbols)),
                trap: trap.map(|t| t.to_string()),
                rs1: sources[0],
                rs2: sources[1],
                rd: instr.and_then(|i| i.dest()),
                imm: instr.map(|i| i.imm),
                control: Some(Control::of(instr)),
                ..empty(name, None)
            }
        };
        let if_id = match &self.if_id {
            Slot::Bubble(c) => empty("IF/ID", Some(*c)),
            Slot::Valid(d) => LatchView {
                predicted_next: Some(d.predicted_next),
                ..valid("IF/ID", &d.tag, d.trap, d.tag.raw.and_then(decode))
            },
        };
        let id_ex = match &self.id_ex {
            Slot::Bubble(c) => empty("ID/EX", Some(*c)),
            Slot::Valid(e) => LatchView {
                rs1_value: Some(e.a),
                rs2_value: Some(e.b),
                predicted_next: Some(e.predicted_next),
                ..valid("ID/EX", &e.tag, e.trap, e.instr)
            },
        };
        let ex_mem = match &self.ex_mem {
            Slot::Bubble(c) => empty("EX/MEM", Some(*c)),
            Slot::Valid(m) => LatchView {
                alu_result: Some(m.result),
                store_value: m.instr.filter(|i| i.op.is_store()).map(|_| m.store_value),
                branch_taken: m.instr.filter(|i| i.op.is_branch()).map(|_| m.taken),
                ..valid("EX/MEM", &m.tag, m.trap, m.instr)
            },
        };
        let mem_wb = match &self.mem_wb {
            Slot::Bubble(c) => empty("MEM/WB", Some(*c)),
            Slot::Valid(w) => LatchView {
                write_value: w.instr.and_then(|i| i.dest()).map(|_| w.value),
                ..valid("MEM/WB", &w.tag, w.trap, w.instr)
            },
        };
        vec![if_id, id_ex, ex_mem, mem_wb]
    }
}
