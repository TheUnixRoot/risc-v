// Panel derecho: métricas, registros y consola.
import { $, ABI, h, hex, num, pct } from './util.js';

const STACK = [['useful', 'útiles'], ['data', 'riesgos de datos'], ['control', 'saltos'], ['cache_i', 'L1I'], ['cache_d', 'L1D'], ['trap', 'traps'], ['idle', 'WFI'], ['startup', 'arranque']];
const dec = (x) => (x == null ? '–' : x.toLocaleString('es-ES', { minimumFractionDigits: 2, maximumFractionDigits: 3 }));

/** Cifra completa mientras quepa en su casilla; después, en millones. */
const big = (n) => (n < 1e8 ? num(n) : `${(n / 1e6).toLocaleString('es-ES', { maximumFractionDigits: 1 })} M`);

export function renderMetrics(state) {
  const m = state.metrics;
  const kpi = (value, label, title) => h('div', { class: 'kpi', title }, h('b', {}, value), h('span', {}, label));
  const stalls = m.data_stalls + m.cache_stalls;
  const amat = [state.amat?.instruction, state.amat?.data];
  const parts = { useful: m.instructions_retired, ...m.cpi_stack };
  const tiles = [
    kpi(big(m.cycles), 'Ciclo', `${num(m.cycles)} ciclos`),
    kpi(big(m.instructions_retired), 'Instrucciones', `${num(m.instructions_retired)} instrucciones retiradas en WB`),
    kpi(dec(m.cpi), 'CPI', 'Ciclos por instrucción'),
    kpi(dec(m.ipc), 'IPC', 'Instrucciones por ciclo'),
    kpi(big(stalls), 'Stalls', `Ciclos parados. Datos: ${m.data_stalls} (load-use: ${m.load_use_stalls}). Caché: ${m.cache_stalls}`),
    kpi(big(m.flushes), 'Flushes', `Instrucciones anuladas en ${m.control_hazards} cambios de rumbo`),
    kpi(pct(m.branch_accuracy), 'Acierto saltos', `${m.branch_mispredictions} fallos de predicción en ${m.branch_total} saltos condicionales`),
    kpi(pct(state.l1i?.hit_rate), 'Aciertos L1I'),
    kpi(pct(state.l1d?.hit_rate), 'Aciertos L1D'),
    state.l2 && kpi(pct(state.l2.hit_rate), 'Aciertos L2'),
    state.l2 && kpi(amat.map((x) => (x == null ? '–' : x.toLocaleString('es-ES', { maximumFractionDigits: 1 }))).join(' / '), 'AMAT I / D', 'Tiempo medio de acceso a memoria, en ciclos: instrucciones y datos'),
    (state.l2 || m.traps_taken > 0) && kpi(num(m.traps_taken), 'Traps', 'Interrupciones y excepciones atendidas por el manejador'),
  ].filter(Boolean);
  while (tiles.length % 3) tiles.push(h('div', { class: 'kpi' }));
  const total = Object.values(parts).reduce((a, b) => a + b, 0);
  $('metrics').replaceChildren(
    h('div', { class: 'kpis' }, tiles),
    !state.pipeline ? '' : h('div', { class: 'stack' },
      h('div', { class: 'stack-bar', role: 'img', 'aria-label': 'Reparto de los ciclos' },
        STACK.map(([k, name]) => parts[k] > 0 && h('i', { class: `k-${k}`, title: `${name}: ${num(parts[k])} ciclos`, style: { width: `${(100 * parts[k]) / total}%` } }))),
      h('div', { class: 'stack-key' }, total === 0 ? 'Reparto de los ciclos por causa' : STACK.map(([k, name]) => parts[k] > 0 &&
        h('span', {}, h('i', { class: `k-${k}` }), `${name} ${Math.round((100 * parts[k]) / total)} %`)))));
}

const FORMATS = {
  hex: (v) => hex(v),
  dec: (v) => String(v | 0),
  udec: (v) => String(v >>> 0),
  bin: (v) => (v >>> 0).toString(2).padStart(32, '0').replace(/(.{8})(?=.)/g, '$1_'),
};

export function renderRegisters(state, changed) {
  const kind = $('reg-format').value;
  const box = $('registers');
  box.classList.toggle('wide', kind === 'bin');
  box.replaceChildren(...state.registers.map((v, i) => h('div', {
    class: `reg${v === 0 ? ' zero' : ''}${changed.has(i) ? ' changed' : ''}`,
    title: `x${i} (${ABI[i]})\n${hex(v)}\n${v | 0}\n${v >>> 0}`,
  }, h('span', { class: 'n' }, `x${i}`), h('span', { class: 'abi' }, ABI[i]), h('span', { class: 'v' }, FORMATS[kind](v)))));
}

/** Consola: «Limpiar» solo oculta lo ya mostrado; el estado de la máquina no cambia. */
export class Console {
  constructor() {
    this.box = $('console');
    this.hidden = 0;
    this.text = '';
    $('btn-clear').addEventListener('click', () => { this.hidden = this.text.length; this.render(); });
  }
  update(state) {
    this.text = state.console.text + (state.console.truncated ? '\n[salida truncada a 256 KiB]' : '');
    this.hidden = Math.min(this.hidden, this.text.length);
    this.render();
  }
  render() {
    const visible = this.text.slice(this.hidden);
    if (this.box.textContent === visible) return;
    this.box.textContent = visible;
    this.box.scrollTop = this.box.scrollHeight;
  }
}
