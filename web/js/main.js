// Punto de entrada: conecta los controles con la API y reparte el estado entre las vistas.
import { $, h, hex, store, toast } from './util.js';
import { api, ApiError } from './api.js';
import { Editor } from './editor.js';
import { Listing } from './listing.js';
import { PipelineView } from './pipeline.js';
import { GanttView } from './gantt.js';
import { CacheView } from './caches.js';
import { MemoryView } from './memory.js';
import { Console, renderMetrics, renderRegisters } from './status.js';
import { openConfig, summary } from './config.js';

const RUN_CHUNK = 100_000;

let state = null;
let program = null;
let examples = [];
let changed = new Set();
/** Ciclo mostrado antes del último avance: lo posterior se resalta como nuevo. */
let since = 0;
let running = false;
let busy = false;
let tab = 'pipeline';

const editor = new Editor({ onChange: () => { setDirty(true); store.set('rv32.source', editor.value); } });
const listing = new Listing({ onToggle: toggleBreakpoint, onSelect: (ins) => ins.line && editor.reveal(ins.line) });
const out = new Console();
const views = {
  pipeline: new PipelineView($('view-pipeline')),
  gantt: new GanttView($('view-gantt')),
  cache: new CacheView($('view-cache'), { onEnable: (key) => action(() => configure({ [key]: { enabled: true } })) }),
  memory: new MemoryView($('view-memory')),
};

// --- Estado ------------------------------------------------------------------

function applyState(next, { forward = false } = {}) {
  if (program && next.program_id !== program.program_id) throw new SessionLost();
  changed = new Set();
  if (forward && state) next.registers.forEach((v, i) => v !== state.registers[i] && changed.add(i));
  if (next.register_write) changed.add(next.register_write.reg);
  since = forward && state ? state.cycle : next.cycle - 1;
  state = next;
  render();
}

class SessionLost extends ApiError {
  constructor() { super('El servidor ya no conserva esta sesión (se reinició o caducó).'); }
}

function setProgram(p) {
  program = p;
  store.set('rv32.program', String(p.program_id));
  store.set('rv32.name', p.name);
  $('file-name').textContent = p.kind === 'elf' ? `en marcha: ${p.name} (ELF)` : p.name;
  $('file-name').title = $('file-name').textContent;
  listing.setProgram(p);
  views.memory.setProgram(p);
}

function loaded(res) {
  state = null;
  setProgram(res.program);
  applyState(res.state);
}

/** Map(pc → etapas) de lo que hay en vuelo, sin lo anulado. */
function stagesByPc() {
  const map = new Map();
  if (state.pipeline) {
    for (const st of state.pipeline.stages) {
      if (st.pc != null && st.raw != null && st.state !== 'FLUSH') map.set(st.pc, [...(map.get(st.pc) ?? []), st.stage]);
    }
  } else if (!state.halt) map.set(state.pc, ['IF']);
  return map;
}

function render() {
  const stages = stagesByPc();
  listing.update(stages, new Set(state.breakpoints), !state.pipeline);
  const live = new Map();
  if (program.kind === 'asm' && $('dirty').hidden) {
    for (const [pc, list] of stages) {
      const line = program.listing[(pc - program.listing[0]?.pc) / 4]?.line;
      if (line) live.set(line, list[list.length - 1]);
    }
  }
  editor.setLive(live);
  const order = ['EX', 'ID', 'IF', 'MEM', 'WB'];
  const lead = order.map((s) => [...stages].find(([, l]) => l.includes(s))?.[0]).find((pc) => pc != null);
  if (lead != null && state.tick > 0) listing.reveal(lead);

  renderMetrics(state);
  renderRegisters(state, changed);
  out.update(state);
  renderTab();
  $('config-summary').textContent = summary(state.config);
  $('config-summary').title = summary(state.config);
  renderControls();
}

function renderTab() {
  if (tab === 'memory') views.memory.update(state, since);
  else views[tab].update(state);
}

function renderControls() {
  const halted = Boolean(state?.halt);
  const idle = !busy && !running && state;
  $('btn-step').disabled = !idle || halted;
  $('btn-back').disabled = !idle || !state.can_step_back;
  $('btn-reset').disabled = !state;
  $('btn-run').disabled = !state || (halted && !running);
  $('btn-run').classList.toggle('running', running);
  $('run-label').textContent = running ? 'Pausar' : 'Ejecutar';
  for (const id of ['btn-assemble', 'btn-elf', 'example', 'btn-config']) $(id).disabled = !idle;
}

function setStatus(kind, text) {
  const el = $('status');
  el.dataset.kind = kind;
  el.textContent = el.title = text;
}

function describeState(stop) {
  const h = state.halt;
  if (h) return setStatus(h.reason === 'trap' ? 'error' : 'done', h.message[0].toUpperCase() + h.message.slice(1));
  if (stop?.reason === 'breakpoint') return setStatus('break', `Breakpoint en ${hex(stop.pc)}`);
  if (state.ebreak) return setStatus('break', 'Detenido en ebreak');
  setStatus('ready', state.tick === 0 ? 'Listo' : `En pausa, ciclo ${state.cycle}`);
}

function setDirty(dirty) {
  $('dirty').hidden = !dirty;
  if (dirty) editor.setLive(new Map());
}

function showProblems(list) {
  editor.setErrors(list);
  $('problems').hidden = !list.length;
  $('problems').replaceChildren(...list.map((e) => h('li', {},
    h('button', { onclick: () => editor.goTo(e.line, e.column) }, `Línea ${e.line}, columna ${e.column}: ${e.message}`))));
}

// --- Acciones ----------------------------------------------------------------

/** Ejecuta una operación contra el servidor, de una en una. */
async function action(fn) {
  if (busy) return;
  busy = true;
  renderControls();
  try {
    await fn();
  } catch (e) {
    await fail(e);
  } finally {
    busy = false;
    renderControls();
  }
}

async function fail(e) {
  running = false;
  if (e instanceof SessionLost) {
    toast(`${e.message} Se vuelve a cargar el programa.`, 'error');
    await recover();
    return;
  }
  if (!(e instanceof ApiError)) console.error(e);
  toast(e.message, 'error');
  if (state) describeState();
  else setStatus('error', e.message);
}

async function recover() {
  try {
    const config = state?.config;
    if (program?.kind === 'asm') {
      loaded(await api.loadAsm(editor.value, program.name, config));
      setDirty(false);
    } else loaded({ program: await api.program(), state: await api.state() });
    describeState();
  } catch (e) {
    toast(e.message, 'error');
  }
}

async function assemble(name = program?.kind === 'asm' ? program.name : 'programa.s', config = null) {
  // Los breakpoints siguen a su línea aunque cambien las direcciones.
  const lines = new Set(program?.kind === 'asm'
    ? program.listing.filter((i) => state.breakpoints.includes(i.pc) && i.line).map((i) => i.line) : []);
  let res;
  try {
    res = await api.loadAsm(editor.value, name, config);
  } catch (e) {
    if (!e.diagnostics?.length) throw e;
    showProblems(e.diagnostics);
    editor.reveal(e.diagnostics[0].line);
    setStatus('error', e.diagnostics.length === 1 ? 'Hay 1 error de ensamblado' : `Hay ${e.diagnostics.length} errores de ensamblado`);
    return;
  }
  showProblems([]);
  setDirty(false);
  store.set('rv32.source', editor.value);
  store.set('rv32.assembled', editor.value);
  const pcs = [];
  for (const i of res.program.listing) if (lines.delete(i.line)) pcs.push(i.pc);
  if (pcs.length) res.state.breakpoints = (await api.breakpoints(pcs)).breakpoints;
  loaded(res);
  describeState();
}

async function loadExample(id) {
  const e = examples.find((x) => x.id === id);
  if (!e) return;
  if (!$('dirty').hidden && !confirm('El código tiene cambios sin ensamblar. ¿Sustituirlo por el ejemplo?')) {
    $('example').value = '';
    return;
  }
  const before = summary(state.config);
  state.breakpoints = [];
  editor.value = e.source;
  await assemble(`${e.id}.s`, e.recommended);
  if (summary(state.config) !== before) toast(`Hardware ajustado para este ejemplo: ${summary(state.config)}`);
}

async function configure(patch) {
  const res = await api.config(patch);
  applyState(res.state);
  describeState();
}

async function toggleBreakpoint(pc) {
  if (running) return;
  await action(async () => {
    const set = new Set(state.breakpoints);
    if (!set.delete(pc)) set.add(pc);
    state.breakpoints = (await api.breakpoints([...set])).breakpoints;
    listing.update(stagesByPc(), new Set(state.breakpoints), !state.pipeline);
  });
}

const step = () => state && !state.halt && !running && action(async () => {
  applyState((await api.step()).state, { forward: true });
  describeState();
});
const stepBack = () => state?.can_step_back && !running && action(async () => {
  applyState((await api.stepBack()).state);
  describeState();
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function run() {
  if (running || busy || !state || state.halt) return;
  running = true;
  renderControls();
  setStatus('running', 'Ejecutando…');
  let stop = null;
  try {
    while (running) {
      const speed = Number($('speed').value);
      const started = performance.now();
      const res = await api.run(speed ? 1 : RUN_CHUNK);
      if (!running) { applyState(res.state, { forward: true }); break; }
      applyState(res.state, { forward: true });
      stop = res.stop;
      if (stop.reason !== 'max_cycles') break;
      if (speed) await sleep(Math.max(0, 1000 / speed - (performance.now() - started)));
      else await sleep(0);
    }
    running = false;
    describeState(stop);
  } catch (e) {
    await fail(e);
  }
  running = false;
  renderControls();
}

const toggleRun = () => { if (running) running = false; else run(); };

async function reset() {
  if (running) {
    running = false;
    while (busy) await sleep(5);
    await sleep(0);
  }
  await action(async () => {
    applyState((await api.reset()).state);
    describeState();
  });
}

// --- Controles -----------------------------------------------------------------

function selectTab(name, focus = false) {
  tab = name;
  for (const b of document.querySelectorAll('[role="tab"]')) {
    const on = b.id === `tab-${name}`;
    b.setAttribute('aria-selected', String(on));
    b.tabIndex = on ? 0 : -1;
    $(b.getAttribute('aria-controls')).hidden = !on;
    if (on && focus) b.focus();
  }
  if (state) renderTab();
}

function bind() {
  $('btn-assemble').addEventListener('click', () => action(() => assemble()));
  $('btn-step').addEventListener('click', step);
  $('btn-back').addEventListener('click', stepBack);
  $('btn-run').addEventListener('click', toggleRun);
  $('btn-reset').addEventListener('click', reset);
  $('btn-config').addEventListener('click', () => openConfig(state.config, configure));
  $('example').addEventListener('change', (e) => action(() => loadExample(e.target.value)));
  $('reg-format').addEventListener('change', () => state && renderRegisters(state, changed));
  $('btn-elf').addEventListener('click', () => $('file-elf').click());
  $('file-elf').addEventListener('change', (e) => {
    const [file] = e.target.files;
    e.target.value = '';
    if (!file) return;
    action(async () => {
      loaded(await api.loadElf(file));
      showProblems([]);
      setDirty(false);
      $('example').value = '';
      describeState();
      toast(`Cargado ${file.name}: ${program.listing.length} instrucciones.`);
    });
  });

  const tabs = [...document.querySelectorAll('[role="tab"]')].map((b) => b.id.slice(4));
  for (const name of tabs) {
    $(`tab-${name}`).addEventListener('click', () => selectTab(name));
    $(`tab-${name}`).addEventListener('keydown', (e) => {
      const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (d) selectTab(tabs[(tabs.indexOf(name) + d + tabs.length) % tabs.length], true);
    });
  }

  document.addEventListener('keydown', (e) => {
    if ($('config-dialog').open) return;
    const action_ = e.key === 'F10' ? (e.shiftKey ? stepBack : step)
      : e.key === 'F5' && !e.ctrlKey && !e.shiftKey ? toggleRun
        : e.key === 'Enter' && (e.ctrlKey || e.metaKey) ? () => !running && action(() => assemble()) : null;
    if (action_) { e.preventDefault(); action_(); }
  });

  const pane = $('editor-pane');
  const resize = (h_) => { pane.style.flex = `0 0 ${Math.max(90, Math.min(h_, pane.parentElement.clientHeight - 100))}px`; };
  $('splitter').addEventListener('pointerdown', (e) => {
    e.preventDefault();
    $('splitter').setPointerCapture(e.pointerId);
    const offset = e.clientY - pane.clientHeight;
    const move = (m) => resize(m.clientY - offset);
    $('splitter').addEventListener('pointermove', move);
    $('splitter').addEventListener('pointerup', () => $('splitter').removeEventListener('pointermove', move), { once: true });
  });
  $('splitter').addEventListener('keydown', (e) => {
    const d = { ArrowUp: -24, ArrowDown: 24 }[e.key];
    if (d) { e.preventDefault(); resize(pane.clientHeight + d); }
  });
}

async function start() {
  bind();
  try {
    examples = (await api.examples()).examples;
    $('example').append(h('option', { value: '', disabled: true }, 'Elige un ejemplo…'),
      ...examples.map((e) => h('option', { value: e.id, title: e.description }, `${e.id.slice(0, 2)} · ${e.title}`)));
    const [current, first] = [await api.state(), examples[0]];
    // Al recargar la página se recupera la sesión tal como estaba.
    const saved = store.get('rv32.program') === String(current.program_id) ? store.get('rv32.source') : null;
    editor.value = saved ?? first.source;
    if (saved != null) {
      setProgram(await api.program());
      applyState(current);
      $('example').value = examples.find((e) => `${e.id}.s` === program.name)?.id ?? '';
      if (program.kind === 'asm') {
        setDirty(store.get('rv32.assembled') !== saved);
      }
      describeState();
    } else {
      state = current;
      $('example').value = first.id;
      await assemble(`${first.id}.s`);
    }
  } catch (e) {
    await fail(e);
  }
  renderControls();
}

start();
