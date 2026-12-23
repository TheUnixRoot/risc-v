// Punto de entrada: conecta los controles con la API y reparte el estado entre las vistas.
import { $, h, hex, num, store, toast } from './util.js';
import { api, ApiError, openSession } from './api.js';
import { Editor } from './editor.js';
import { Listing } from './listing.js';
import { PipelineView } from './pipeline.js';
import { GanttView } from './gantt.js';
import { CacheView } from './caches.js';
import { MemoryView } from './memory.js';
import { SocView } from './soc.js';
import { Console, renderMetrics, renderRegisters } from './status.js';
import { openConfig, summary } from './config.js';

const RUN_CHUNK = 100_000;

let state = null;
let program = null;
let examples = [];
let changed = new Set();
/** Ciclo mostrado antes del último avance: lo posterior se resalta como nuevo. */
let since = 0;
let tab = 'pipeline';
/** Último código ensamblado con éxito: sirve para rehacer la sesión si el servidor la pierde. */
let assembled = null;
let chosen = ''; // ejemplo seleccionado

// Las operaciones contra el servidor van en cola, de una en una.
let queue = Promise.resolve();
let busy = 0;
let recovering = null;

let running = false;
let runner = Promise.resolve(); // termina cuando el bucle de ejecución se ha detenido
let turbo = false; // la ejecución en marcha es la del modo turbo
let inputs = Promise.resolve(); // mandos, interruptores y UART, en orden
let wake = null; // interrumpe la espera entre dos ciclos animados

const editor = new Editor({ onChange: () => { setDirty(true); store.set('rv32.source', editor.value); } });
const listing = new Listing({ onToggle: (pc) => toggleBreakpoint(pc), onSelect: (ins) => ins.line && editor.reveal(ins.line) });
const out = new Console();
const views = {
  pipeline: new PipelineView($('view-pipeline')),
  gantt: new GanttView($('view-gantt')),
  cache: new CacheView($('view-cache'), { onEnable: (key) => exclusive(() => configure({ [key]: { enabled: true } })) }),
  memory: new MemoryView($('view-memory'), {
    onLost: () => action(async () => applyState(await api.state())),
  }),
  soc: new SocView($('view-soc'), {
    screen: (since) => api.screen(since),
    buttons: (mask) => feed(() => api.buttons(mask)),
    switches: (mask) => feed(() => api.switches(mask)),
    uart: (text) => feed(async () => {
      const res = await api.uart(text);
      if (res.dropped) toast(`La cola de recepción está llena: se han perdido ${res.dropped} bytes.`, 'error');
      return res;
    }),
    turbo: () => toggleTurbo(),
  }),
};

// --- Estado ------------------------------------------------------------------

function applyState(next, { forward = false } = {}) {
  if (program && next.program_id !== program.program_id) throw new SessionLost();
  changed = new Set();
  if (forward && state) next.registers.forEach((v, i) => v !== state.registers[i] && changed.add(i));
  if (next.register_write) changed.add(next.register_write.reg);
  since = forward && state ? state.cycle : next.cycle - 1;
  state = next;
  store.set('rv32.config', JSON.stringify(next.config));
  render();
}

class SessionLost extends ApiError {
  constructor() { super('El servidor ya no conserva esta sesión (se reinició o caducó).'); }
}

function setProgram(p) {
  program = p;
  store.set('rv32.program', String(p.program_id));
  if (p.kind === 'asm') store.set('rv32.name', p.name);
  $('file-name').textContent = p.kind === 'elf' ? `en marcha: ${p.name} (ELF)` : p.name;
  $('file-name').title = $('file-name').textContent;
  listing.setProgram(p);
  views.memory.setProgram(p);
}

function loaded(res) {
  state = null;
  views.soc.restarted();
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
  const off = { step: !state || running || state.halt, back: running || !state?.can_step_back, run: !state || (state.halt && !running), reset: !state };
  // aria-disabled y no disabled: un botón deshabilitado perdería el foco del teclado.
  for (const [id, v] of Object.entries(off)) $(`btn-${id}`).setAttribute('aria-disabled', String(Boolean(v)));
  $('btn-run').classList.toggle('running', running);
  $('run-label').textContent = running ? 'Pausar' : 'Ejecutar';
  views.soc.setEnabled(!off.run);
  views.soc.setTurbo(running && turbo);
  document.body.setAttribute('aria-busy', String(busy > 0));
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

/** Encola una operación. Los errores se muestran al usuario; la promesa nunca falla. */
function action(fn) {
  busy++;
  renderControls();
  queue = queue.then(fn).catch(fail).finally(() => {
    busy--;
    renderControls();
  });
  return queue;
}

/** Como `action`, pero antes detiene la ejecución continua. */
function exclusive(fn) {
  const stopped = pause();
  return action(async () => {
    await stopped;
    await fn();
  });
}

async function fail(e) {
  running = false;
  if (e instanceof SessionLost) {
    try {
      // La ejecución y los mandos pueden notar la pérdida a la vez: se recupera una sola vez.
      recovering ??= recover(state.config).finally(() => { recovering = null; });
      await recovering;
      return;
    } catch (again) {
      e = again;
    }
  }
  if (!(e instanceof ApiError)) console.error(e);
  toast(e.message, 'error');
  if (state) describeState();
  else setStatus('error', e.message);
}

/** Rehace la sesión perdida con lo último que se ensambló, sin tocar el editor. */
async function recover(config) {
  const wasElf = program.kind === 'elf';
  const breakpoints = wasElf ? [] : state.breakpoints;
  const name = store.get('rv32.name') ?? 'programa.s';
  const res = await api.loadAsm(assembled ?? examples[0].source, name, config);
  loaded(res);
  await restoreBreakpoints(breakpoints);
  describeState();
  toast(wasElf
    ? 'El servidor perdió esta sesión y con ella el ELF: vuelve a subirlo.'
    : 'El servidor perdió esta sesión. El programa se ha vuelto a cargar desde el principio.', 'error');
}

/** Repone los breakpoints de un programa recién cargado. */
async function restoreBreakpoints(pcs) {
  if (!pcs.length) return;
  state.breakpoints = (await api.breakpoints(pcs)).breakpoints;
  listing.update(stagesByPc(), new Set(state.breakpoints), !state.pipeline);
}

async function assemble(name = store.get('rv32.name') ?? 'programa.s', config = null) {
  const source = editor.value;
  // Los breakpoints siguen a su línea aunque se haya movido al editar.
  const lines = new Set(program?.kind === 'asm'
    ? program.listing.filter((i) => state.breakpoints.includes(i.pc) && i.line).map((i) => i.line) : []);
  const origin = [...editor.origin];
  let res;
  try {
    res = await api.loadAsm(source, name, config);
  } catch (e) {
    if (!e.diagnostics?.length) throw e;
    if (editor.value === source) {
      showProblems(e.diagnostics);
      editor.reveal(e.diagnostics[0].line);
    }
    setStatus('error', e.diagnostics.length === 1 ? 'Hay 1 error de ensamblado' : `Hay ${e.diagnostics.length} errores de ensamblado`);
    return;
  }
  const pcs = [];
  for (const i of res.program.listing) if (i.line && lines.delete(origin[i.line - 1])) pcs.push(i.pc);
  assembled = source;
  store.set('rv32.assembled', source);
  editor.markAssembled(source);
  showProblems([]);
  setDirty(editor.value !== source);
  loaded(res);
  await restoreBreakpoints(pcs);
  describeState();
}

async function loadExample(id) {
  const e = examples.find((x) => x.id === id);
  if (!e) return;
  const mine = editor.value.trim() && !examples.some((x) => x.source === editor.value);
  if (mine && !confirm('El ejemplo sustituirá el código que has escrito. ¿Continuar?')) {
    $('example').value = chosen;
    return;
  }
  const before = summary(state.config);
  state.breakpoints = [];
  editor.value = e.source;
  store.set('rv32.source', e.source);
  chosen = id;
  await assemble(`${e.id}.s`, e.recommended);
  if (e.soc) selectTab('soc');
  if (e.soc) toast('Este programa usa la pantalla y los mandos: pulsa «Modo Turbo Display».');
  else if (summary(state.config) !== before) toast(`Hardware ajustado para este ejemplo: ${summary(state.config)}`);
}

async function configure(patch) {
  const res = await api.config(patch);
  if (res.state.program_id !== program.program_id) {
    await recover({ ...state.config, ...patch, l1i: { ...state.config.l1i, ...patch.l1i }, l1d: { ...state.config.l1d, ...patch.l1d }, l2: { ...state.config.l2, ...patch.l2 } });
    return;
  }
  views.soc.restarted();
  applyState(res.state);
  describeState();
}

const toggleBreakpoint = (pc) => action(async () => {
  const set = new Set(state.breakpoints);
  if (!set.delete(pc)) set.add(pc);
  const res = await api.breakpoints([...set]);
  if (res.program_id !== program.program_id) throw new SessionLost();
  state.breakpoints = res.breakpoints;
  listing.update(stagesByPc(), new Set(state.breakpoints), !state.pipeline);
});

// Con F10 mantenido, las repeticiones que llegan con otra petición en curso se descartan.
const step = () => state && !state.halt && !running && !busy && action(async () => {
  views.soc.syncButtons();
  await inputs;
  applyState((await api.step()).state, { forward: true });
  describeState();
});
const stepBack = () => state?.can_step_back && !running && !busy && action(async () => {
  applyState((await api.stepBack()).state);
  describeState();
});

const sleep = (ms) => new Promise((resolve) => {
  wake = resolve;
  setTimeout(resolve, ms);
});

async function runLoop() {
  if (!running) return;
  setStatus('running', 'Ejecutando…');
  let stop = null;
  try {
    views.soc.syncButtons();
    await inputs;
    if (turbo) stop = await turboLoop();
    while (running && !turbo && stop === null) {
      const speed = Number($('speed').value);
      const started = performance.now();
      const res = await api.run(speed ? 1 : RUN_CHUNK);
      applyState(res.state, { forward: true });
      if (res.stop.reason !== 'max_cycles') stop = res.stop;
      else if (running) await sleep(speed ? Math.max(0, 1000 / speed - (performance.now() - started)) : 0);
    }
    running = false;
    describeState(stop);
  } catch (e) {
    await fail(e);
  }
  renderControls();
}

function run(fast = false) {
  if (running || busy || !state || state.halt) return;
  running = true;
  turbo = fast;
  renderControls();
  // Encadenado al anterior: pausar y reanudar deprisa nunca deja dos bucles a la vez.
  runner = runner.then(runLoop);
}

/** Envía una entrada externa sin esperar a la ejecución: también valen a mitad de una ráfaga. */
function feed(send) {
  inputs = inputs.then(async () => {
    const res = await send();
    if (program && res.program_id !== program.program_id) {
      // Puede ser una carga en curso o una sesión perdida: lo decide el estado, ya en la cola.
      action(async () => applyState(await api.state(), { forward: true }));
      return;
    }
    state.soc = res.soc;
    views.soc.setSoc(res.soc);
  }).catch((e) => { action(() => { throw e; }); }); // sin esperar a la cola, que puede esperar a las entradas
  return inputs;
}

const nextFrame = () => new Promise((resolve) => {
  wake = resolve; // la pausa no espera: con la pestaña oculta no hay fotogramas
  requestAnimationFrame(resolve);
});

/**
 * Modo turbo: en cada fotograma del navegador simula el tiempo transcurrido al reloj elegido,
 * deteniéndose en cada FB_COMMIT para mostrarlo. Devuelve por qué se ha parado.
 */
async function turboLoop() {
  const soc = views.soc;
  let last = performance.now();
  let budget = 0; // ciclos que faltan por simular
  let sample = { at: last, frames: 0, cycles: 0, drawn: 0 };
  let synced = last - 800; // el primer refresco de los paneles llega enseguida
  let stop = null;
  let painted = nextFrame();
  while (running && stop === null) {
    // Mientras el navegador pinta un fotograma ya se simula el siguiente; más adelante, no.
    await painted;
    const now = performance.now();
    // Como mucho se recuperan 100 ms: si la máquina no llega, el programa va más lento.
    budget = Math.min(budget + soc.cyclesPerMs * (now - last), soc.cyclesPerMs * 100);
    last = now;
    painted = nextFrame();
    do {
      const res = await api.burst(Math.max(1, Math.min(RUN_CHUNK, Math.floor(budget))), soc.version);
      if (res.program_id !== program.program_id) throw new SessionLost();
      budget = Math.max(0, budget - res.cycles);
      sample.cycles += res.cycles;
      soc.setSoc(res.soc);
      if (soc.setScreen(res.framebuffer)) sample.drawn++;
      setStatus('running', `Turbo, ciclo ${num(res.cycle)}`);
      if (res.stop.reason === 'frame_commit') {
        sample.frames++;
        break;
      }
      if (res.stop.reason !== 'max_cycles') stop = res.stop;
    } while (running && stop === null && budget >= 1 && performance.now() - now < 50);

    const ms = performance.now() - sample.at;
    if (ms >= 500) {
      soc.showFps({ fps: (1000 * (sample.frames || sample.drawn)) / ms, cyclesPerFrame: sample.frames && sample.cycles / sample.frames, hz: (1000 * sample.cycles) / ms });
      sample = { at: performance.now(), frames: 0, cycles: 0, drawn: 0 };
    }
    // El resto de los paneles se refresca de vez en cuando.
    if (running && stop === null && performance.now() - synced > 1000) {
      applyState(await api.state(), { forward: true });
      synced = performance.now();
    }
  }
  applyState(await api.state(), { forward: true });
  return stop;
}

function pause() {
  running = false;
  wake?.();
  renderControls();
  return runner;
}

const toggleRun = () => (running ? pause() : run());

function toggleTurbo() {
  const start = !(running && turbo);
  const stopped = pause();
  if (start) stopped.then(() => run(true));
}

const reset = () => state && exclusive(async () => {
  const res = await api.reset();
  views.soc.restarted();
  applyState(res.state);
  describeState();
});

const requestAssemble = () => state && exclusive(() => assemble());

/** Aplica la configuración del diálogo; los valores rechazados se devuelven como error. */
async function applyConfig(patch) {
  let rejected = null;
  await exclusive(async () => {
    try {
      await configure(patch);
    } catch (e) {
      rejected = e;
    }
  });
  if (rejected) throw rejected;
}

// --- Controles -----------------------------------------------------------------

function selectTab(name, focus = false) {
  tab = name;
  if (name !== 'soc') views.soc.releaseAll();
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
  $('btn-assemble').addEventListener('click', requestAssemble);
  $('btn-step').addEventListener('click', step);
  $('btn-back').addEventListener('click', stepBack);
  $('btn-run').addEventListener('click', () => toggleRun());
  $('btn-reset').addEventListener('click', reset);
  $('btn-config').addEventListener('click', () => state && openConfig(state.config, applyConfig));
  $('example').addEventListener('change', (e) => exclusive(() => loadExample(e.target.value)));
  $('reg-format').addEventListener('change', () => state && renderRegisters(state, changed));
  $('btn-elf').addEventListener('click', () => $('file-elf').click());
  $('file-elf').addEventListener('change', (e) => {
    const [file] = e.target.files;
    e.target.value = '';
    if (!file) return;
    exclusive(async () => {
      loaded(await api.loadElf(file));
      showProblems([]);
      setDirty(false);
      $('example').value = chosen = '';
      describeState();
      toast(`Cargado ${file.name}: ${program.listing.length} instrucciones.`);
    });
  });

  const tabs = [...document.querySelectorAll('[role="tab"]')].map((b) => b.id.slice(4));
  for (const name of tabs) {
    $(`tab-${name}`).addEventListener('click', (e) => {
      selectTab(name);
      if (name === 'soc') views.soc.refocus(e);
    });
    $(`tab-${name}`).addEventListener('keydown', (e) => {
      const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (d) selectTab(tabs[(tabs.indexOf(name) + d + tabs.length) % tabs.length], true);
    });
  }

  document.addEventListener('keydown', (e) => {
    if ($('config-dialog').open) return;
    const action_ = e.key === 'F10' ? (e.shiftKey ? stepBack : step)
      : e.key === 'F5' && !e.ctrlKey && !e.shiftKey ? toggleRun
        : e.key === 'Enter' && (e.ctrlKey || e.metaKey) ? requestAssemble : null;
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
    await openSession();
    examples = (await api.examples()).examples;
    $('example').append(h('option', { value: '', disabled: true }, 'Elige un ejemplo…'),
      ...examples.map((e) => h('option', { value: e.id, title: e.description }, `${e.id.slice(0, 2)} · ${e.title}`)));

    const saved = { source: store.get('rv32.source'), assembled: store.get('rv32.assembled'), name: store.get('rv32.name'), id: store.get('rv32.program') };
    let config = null;
    try { config = JSON.parse(store.get('rv32.config')); } catch { /* se usa la del servidor */ }
    const current = await api.state();
    const resumed = saved.source != null && saved.id === String(current.program_id);

    if (saved.source == null) {
      editor.value = examples[0].source;
      state = current;
      await assemble(`${examples[0].id}.s`);
      store.set('rv32.source', editor.value);
    } else {
      // Al recargar se recupera la sesión y, si el servidor ya no la tiene, al menos el código.
      assembled = saved.assembled;
      editor.value = saved.assembled ?? saved.source;
      if (saved.assembled != null) editor.markAssembled(saved.assembled);
      editor.value = saved.source;
      setProgram(await api.program());
      applyState(current);
      if (resumed) setDirty(saved.assembled !== saved.source);
      else {
        setDirty(true);
        await assemble(saved.name ?? 'programa.s', config);
      }
    }
    if (program.kind === 'asm') chosen = examples.find((e) => `${e.id}.s` === program.name)?.id ?? '';
    $('example').value = chosen;
    if ($('problems').hidden) describeState();
  } catch (e) {
    await fail(e);
  }
  renderControls();
}

start();
