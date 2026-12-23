// Visor de memoria hexadecimal + ASCII.
import { h, hex, toast } from './util.js';
import { api } from './api.js';

const COLS = 16;
const ROWS = 32;
const LEN = COLS * ROWS;

export class MemoryView {
  constructor(root, { onLost }) {
    this.onLost = onLost;
    this.addr = 0x10000000;
    this.input = h('input', { type: 'text', placeholder: '0x10000000', 'aria-label': 'Dirección hexadecimal', spellcheck: false });
    this.jumps = h('span', { class: 'group' });
    this.table = h('div', { class: 'mem-table', tabindex: 0, 'aria-label': 'Contenido de la memoria' });
    const page = (d) => this.show(this.addr + d * LEN);
    root.append(
      h('div', { class: 'mem-bar' },
        h('form', { onsubmit: (e) => { e.preventDefault(); this.goToInput(); } }, this.input, h('button', { class: 'btn small' }, 'Ir')),
        this.jumps,
        h('button', { class: 'btn small', onclick: () => page(-1), 'aria-label': 'Página anterior' }, '‹'),
        h('button', { class: 'btn small', onclick: () => page(1), 'aria-label': 'Página siguiente' }, '›'),
        this.follow = h('button', { class: 'btn small', 'aria-pressed': 'false', title: 'Saltar a la última dirección escrita', onclick: () => this.lastWrite() }, 'Última escritura')),
      this.table,
      h('div', { class: 'mem-legend' },
        h('span', {}, h('i', { class: 'swatch w0' }), 'escrito en el último paso'),
        h('span', {}, h('i', { class: 'swatch w1' }), 'escrito hace poco'),
        h('span', {}, h('i', { class: 'swatch sp' }), 'cima de la pila (sp)'),
        h('span', {}, 'Muestra lo que ve el programa, incluidas las líneas de L1D aún no volcadas.')));
  }

  setProgram(program) {
    this.programId = program.program_id;
    const at = (kind) => program.segments.find((x) => x.kind === kind)?.base;
    const jumps = [['.text', at('text')], ['.data', at('data')], ['heap', at('heap')]];
    this.jumps.replaceChildren(
      ...jumps.filter(([, a]) => a != null).map(([name, a]) => h('button', { class: 'btn small', onclick: () => this.show(a) }, name)),
      h('button', { class: 'btn small', onclick: () => this.show(this.sp - 64) }, 'pila (sp)'));
    this.addr = at('data') ?? program.entry & ~15;
    this.last = null;
  }

  goToInput() {
    const t = this.input.value.trim().replace(/^0x/i, '');
    if (!/^[0-9a-f]{1,8}$/i.test(t)) {
      toast('Escribe una dirección hexadecimal de hasta 8 dígitos, por ejemplo 0x10000000.', 'error');
      return;
    }
    this.show(parseInt(t, 16));
  }

  lastWrite() {
    const w = this.last?.recent_writes.at(-1);
    if (w) this.show(w.addr - 64);
    else toast('El programa aún no ha escrito en memoria.');
  }

  show(addr) {
    const max = 2 ** 32 - LEN;
    this.addr = Math.min(Math.max(0, addr), max) & ~15;
    this.addr = this.addr >>> 0;
    return this.refresh();
  }

  /** `since`: ciclo a partir del cual una escritura se considera «del último paso». */
  update(state, since) {
    this.sp = state.registers[2];
    this.since = since;
    return this.refresh();
  }

  async refresh() {
    const ticket = (this.ticket = (this.ticket ?? 0) + 1);
    let m;
    try {
      m = await api.memory(this.addr, LEN);
    } catch (e) {
      toast(e.message, 'error');
      return;
    }
    if (ticket !== this.ticket) return; // ha llegado tarde: ya hay otra petición
    if (m.program_id !== this.programId) {
      this.onLost();
      return;
    }
    this.last = m;
    const written = new Map();
    for (const w of m.recent_writes) {
      for (let i = 0; i < w.width; i++) written.set(w.addr + i, w.cycle > this.since ? 'w0' : 'w1');
    }
    const rows = [];
    for (let r = 0; r < ROWS; r++) {
      const base = m.addr + r * COLS;
      const bytes = [];
      let ascii = '';
      for (let c = 0; c < COLS; c++) {
        const i = r * COLS + c;
        const mapped = m.mapped[i] === '1';
        const text = m.hex.slice(2 * i, 2 * i + 2);
        const v = parseInt(text, 16);
        const cls = [mapped ? (v === 0 ? 'z' : '') : 'u', written.get(base + c), base + c === this.sp && 'sp'].filter(Boolean).join(' ');
        bytes.push(h('span', { class: cls, title: hex(base + c) }, mapped ? text : '··'));
        ascii += mapped ? (v >= 32 && v < 127 ? String.fromCharCode(v) : '.') : ' ';
      }
      rows.push(h('div', { class: 'mem-row' }, h('span', { class: 'a' }, hex(base)), h('span', { class: 'b' }, bytes), h('span', { class: 'asc' }, ascii)));
    }
    this.table.replaceChildren(...rows);
    if (document.activeElement !== this.input) this.input.value = hex(this.addr);
  }
}
