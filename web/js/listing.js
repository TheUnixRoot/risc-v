// Vista PC | Hex | Instrucción con breakpoints. Lista virtual: soporta ELF con miles de líneas.
import { $, h, hex } from './util.js';

const ROW = 22;

export class Listing {
  constructor({ onToggle, onSelect }) {
    this.box = $('listing');
    this.body = $('listing-body');
    this.items = [];
    this.index = new Map();
    this.breakpoints = new Set();
    this.stages = new Map();
    this.onToggle = onToggle;
    this.onSelect = onSelect;
    this.box.addEventListener('scroll', () => this.render());
    new ResizeObserver(() => this.render()).observe(this.box);
  }

  setProgram(program) {
    this.items = [];
    this.index.clear();
    for (const ins of program.listing) {
      if (ins.label) this.items.push({ label: ins.label });
      this.index.set(ins.pc, this.items.length);
      this.items.push(ins);
    }
    this.body.style.height = `${this.items.length * ROW}px`;
    this.box.scrollTop = 0;
    $('listing-info').textContent = `${program.listing.length} instrucciones · entrada ${hex(program.entry)}`;
    this.render();
  }

  update(stages, breakpoints, single = false) {
    this.single = single; // en monociclo no hay etapas: se marca la próxima instrucción
    this.stages = stages;
    this.breakpoints = breakpoints;
    this.render();
  }

  reveal(pc) {
    const i = this.index.get(pc);
    if (i === undefined) return;
    const y = i * ROW;
    const { scrollTop, clientHeight } = this.box;
    if (y < scrollTop + ROW || y > scrollTop + clientHeight - 2 * ROW) {
      this.box.scrollTop = y - clientHeight / 2;
    }
  }

  render() {
    const first = Math.max(0, Math.floor(this.box.scrollTop / ROW) - 4);
    const last = Math.min(this.items.length, first + Math.ceil(this.box.clientHeight / ROW) + 9);
    const focused = this.body.contains(document.activeElement) ? document.activeElement.dataset.pc : null;
    const rows = [];
    for (let i = first; i < last; i++) rows.push(this.row(this.items[i], i));
    this.body.replaceChildren(...rows);
    if (focused) this.body.querySelector(`[data-pc="${focused}"]`)?.focus({ preventScroll: true });
  }

  row(ins, i) {
    const style = { top: `${i * ROW}px` };
    if (ins.pc === undefined) return h('div', { class: 'ins label', style }, `${ins.label}:`);
    const stages = this.stages.get(ins.pc) ?? [];
    const lead = stages[stages.length - 1];
    const on = this.breakpoints.has(ins.pc);
    // Una pseudoinstrucción se muestra junto a la real en la que se convierte.
    const title = ins.source ? `Línea ${ins.line}: ${ins.source}` : ins.disasm;
    return h('div', { class: `ins${lead ? ` live s-${lead}` : ''}`, style, title, onclick: () => this.onSelect(ins) },
      h('button', {
        class: 'bp', 'aria-pressed': String(on), 'data-pc': ins.pc,
        'aria-label': `Breakpoint en ${hex(ins.pc)}`,
        onclick: (e) => { e.stopPropagation(); this.onToggle(ins.pc); },
      }),
      h('span', { class: 'pc' }, hex(ins.pc).slice(2)),
      h('span', { class: 'hex' }, hex(ins.raw).slice(2)),
      h('span', { class: 'txt' }, ins.disasm),
      stages.map((st) => h('span', { class: `chip s-${st}` }, this.single ? 'PC' : st)));
  }
}
