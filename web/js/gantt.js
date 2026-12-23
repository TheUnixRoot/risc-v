// Diagrama espacio-tiempo: instrucciones en filas, ciclos en columnas.
import { h, hex } from './util.js';

const CELL = 38;
const LABEL = 268;
const NAMES = {
  STALL_DATA: 'parada por riesgo de datos', STALL_CACHE: 'parada por fallo de caché', FLUSH: 'anulada',
  IF: 'búsqueda', ID: 'decodificación', EX: 'ejecución', MEM: 'memoria', WB: 'escritura en registro', WAIT: 'WFI: espera una interrupción',
};
const LETTER = { STALL_DATA: 'ST', STALL_CACHE: 'ST$', FLUSH: '✕', WAIT: 'WFI' };

export class GanttView {
  constructor(root) {
    this.follow = h('input', { type: 'checkbox', checked: true });
    this.box = h('div', { class: 'gantt', tabindex: 0, 'aria-label': 'Diagrama espacio-tiempo' });
    const key = (st, text) => h('span', { class: 'key' }, h('span', { class: `cell s-${st}` }, LETTER[st] ?? st), text);
    root.append(
      h('div', { class: 'gantt-bar' },
        ['IF', 'ID', 'EX', 'MEM', 'WB'].map((st) => key(st)),
        key('STALL_DATA', 'riesgo de datos'), key('STALL_CACHE', 'caché'), key('FLUSH', 'anulada'), key('WAIT', 'espera'),
        h('label', {}, this.follow, 'Seguir el ciclo actual')),
      this.box);
  }

  update(state) {
    const g = state.pipeline?.gantt;
    if (!g || !g.rows.length) {
      this.box.replaceChildren(h('p', { class: 'empty' }, state.pipeline
        ? 'Avanza algún ciclo para ver el diagrama.'
        : 'El diagrama espacio-tiempo solo existe en el modo pipeline. Actívalo en Hardware.'));
      return;
    }
    const x = (cycle) => `${LABEL + (cycle - g.first_cycle) * CELL + 1}px`;
    const width = `${LABEL + (g.last_cycle - g.first_cycle + 1) * CELL + 12}px`;
    const head = h('div', { class: 'g-head' }, h('div', { class: 'g-corner' }, 'Instrucción  ·  ciclo →'));
    for (let c = g.first_cycle; c <= g.last_cycle; c++) {
      head.append(h('span', { class: c === g.last_cycle ? 'now' : '', style: { left: x(c) } }, String(c)));
    }
    const rows = g.rows.map((r) => {
      const text = r.text.replace(/0x[0-9a-f]{8} </, '<');
      return h('div', { class: 'g-row' },
        h('div', { class: 'g-label', title: `${hex(r.pc)}  ${r.text}` }, h('span', { class: 'pc' }, hex(r.pc).slice(4)), text),
        r.cells.map((st, i) => h('span', {
          class: `cell s-${st}`, style: { left: x(r.start + i) }, title: `Ciclo ${r.start + i}: ${NAMES[st]}\n${text}`,
        }, LETTER[st] ?? st)));
    });
    const now = h('div', { class: 'g-now', style: { left: x(g.last_cycle) } });
    const { scrollLeft, scrollTop } = this.box;
    this.box.replaceChildren(h('div', { class: 'gantt-inner', style: { width } }, head, ...rows, now));
    if (this.follow.checked) {
      this.box.scrollLeft = this.box.scrollWidth;
      this.box.scrollTop = this.box.scrollHeight;
    } else {
      this.box.scrollLeft = scrollLeft;
      this.box.scrollTop = scrollTop;
    }
  }
}
