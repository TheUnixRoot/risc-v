// Editor de ensamblador: un <textarea> transparente sobre una capa con resaltado.
import { $, h, ABI } from './util.js';

const REGS = new Set([...ABI, 'fp', ...Array.from({ length: 32 }, (_, i) => 'x' + i)]);
const TOKEN = /(#.*|\/\/.*)|("(?:\\.|[^"\\])*"?|'(?:\\.|[^'\\])*'?)|([A-Za-z_.$][\w.$]*\s*:|\d+\s*:)|(\.[A-Za-z_][\w.]*)|(%?[A-Za-z_$][\w.$]*)|(0[xX][0-9a-fA-F]+|0[bB][01]+|\d+)|(\s+|.)/g;

function tokens(line) {
  const out = [];
  let mnemonic = false;
  for (const m of line.matchAll(TOKEN)) {
    const text = m[0];
    let cls = '';
    if (m[1]) cls = 't-com';
    else if (m[2]) cls = 't-str';
    else if (m[3] && !mnemonic) cls = 't-lab';
    else if (m[4] && !mnemonic) { cls = 't-dir'; mnemonic = true; }
    else if (m[5] || m[4] || m[3]) {
      if (!mnemonic) { cls = 't-op'; mnemonic = true; }
      else if (REGS.has(text)) cls = 't-reg';
    } else if (m[6]) cls = 't-num';
    else if (text === ';') mnemonic = false;
    out.push(cls ? h('span', { class: cls }, text) : text);
  }
  return out;
}

export class Editor {
  constructor({ onChange }) {
    this.area = $('source');
    this.layer = $('highlight');
    this.gutter = $('gutter');
    this.lines = [];
    this.nodes = [];
    this.errors = new Map();
    /** Para cada línea actual, su número en el último texto ensamblado (0 si es nueva). */
    this.origin = [];
    this.area.addEventListener('input', () => { this.setErrors([]); this.refresh(); onChange(); });
    this.area.addEventListener('scroll', () => this.syncScroll());
    this.area.addEventListener('keydown', (e) => {
      // Tab sangra; Escape y después Tab permite salir del editor con el teclado.
      if (e.key === 'Escape') this.leaving = true;
      else if (e.key === 'Tab' && !this.leaving && !e.ctrlKey && !e.altKey && !e.metaKey) {
        e.preventDefault();
        this.indent(e.shiftKey);
      } else if (e.key !== 'Shift') this.leaving = false;
    });
  }

  get value() { return this.area.value; }
  set value(text) {
    this.area.value = text;
    this.area.scrollTop = this.area.scrollLeft = 0;
    this.setErrors([]);
    this.refresh();
  }

  /** Sustituye un tramo como si se tecleara, de modo que se pueda deshacer con Ctrl+Z. */
  replace(start, end, text) {
    this.area.setSelectionRange(start, end);
    const command = text ? 'insertText' : 'delete';
    if (start === end && !text) return;
    if (!document.execCommand(command, false, text)) {
      this.area.setRangeText(text, start, end, 'end');
      this.area.dispatchEvent(new Event('input'));
    }
  }

  /** Tab: inserta sangría o, con varias líneas seleccionadas, las sangra todas. */
  indent(back) {
    const { value, selectionStart: a, selectionEnd: b } = this.area;
    if (!back && !value.slice(a, b).includes('\n')) {
      this.replace(a, b, '    ');
      return;
    }
    const start = value.lastIndexOf('\n', a - 1) + 1;
    // Una selección que acaba al principio de una línea no la incluye.
    const last = b > a && value[b - 1] === '\n' ? b - 1 : b;
    const next = value.indexOf('\n', last);
    const end = next < 0 ? value.length : next;
    const old = value.slice(start, end);
    const text = old.split('\n').map((l) => (back ? l.replace(/^(\t| {1,4})/, '') : l && `    ${l}`)).join('\n');
    if (text === old) return;
    this.replace(start, end, text);
    if (a === b) {
      const caret = Math.max(start, a + text.length - old.length);
      this.area.setSelectionRange(caret, caret);
    } else this.area.setSelectionRange(start, start + text.length);
  }

  /** `source` es lo último ensamblado; el texto actual puede haber cambiado ya. */
  markAssembled(source) {
    const lines = source.split('\n');
    this.origin = lines.map((_, i) => i + 1);
    this.track(lines, this.lines);
  }

  /** Traslada `origin` al texto nuevo: lo que va antes y después de la edición no cambia. */
  track(old, next) {
    const min = Math.min(old.length, next.length);
    let head = 0;
    while (head < min && old[head] === next[head]) head++;
    let tail = 0;
    while (tail < min - head && old[old.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
    const edited = this.origin.slice(head, old.length - tail);
    const middle = Array.from({ length: next.length - head - tail }, (_, i) => edited[i] ?? 0);
    this.origin = [...this.origin.slice(0, head), ...middle, ...this.origin.slice(old.length - tail)];
  }

  setErrors(list) {
    if (!list.length && !this.errors.size) return;
    const touched = new Set([...this.errors.keys(), ...list.map((e) => e.line - 1)]);
    this.errors = new Map();
    for (const e of list) if (!this.errors.has(e.line - 1)) this.errors.set(e.line - 1, e);
    for (const i of touched) if (i < this.lines.length) this.paint(i);
  }

  /** Repinta solo las líneas que han cambiado. */
  refresh() {
    const next = this.area.value.split('\n');
    this.track(this.lines, next);
    while (this.nodes.length > next.length) {
      this.nodes.pop().remove();
      this.gutter.lastChild.remove();
    }
    for (let i = 0; i < next.length; i++) {
      if (i >= this.nodes.length) {
        const node = h('div');
        this.nodes.push(node);
        this.layer.append(node);
        this.gutter.append(h('div', {}, String(i + 1)));
      } else if (this.lines[i] === next[i]) continue;
      this.lines[i] = next[i];
      this.paint(i);
    }
    this.lines = next;
    this.syncScroll();
  }

  paint(i) {
    const err = this.errors.get(i);
    const line = this.lines[i];
    let content;
    if (err) {
      const col = Math.min(err.column - 1, line.length);
      const word = /^(?:[\w.$%]+|\S)/.exec(line.slice(col))?.[0] ?? '';
      content = [
        ...tokens(line.slice(0, col)),
        word && h('span', { class: 't-err' }, ...tokens(word)),
        ...tokens(line.slice(col + word.length)),
        h('span', { class: 't-msg' }, err.message),
      ].filter(Boolean);
    } else content = tokens(line);
    this.nodes[i].replaceChildren(...(content.length ? content : ['\n']));
    this.gutter.children[i].classList.toggle('err', Boolean(err));
  }

  syncScroll() {
    this.layer.scrollTop = this.gutter.scrollTop = this.area.scrollTop;
    this.layer.scrollLeft = this.area.scrollLeft;
  }

  /** Marca en el margen las líneas que hay ahora mismo en el pipeline: Map(línea → etapa). */
  setLive(live) {
    for (const el of this.gutter.querySelectorAll('.live')) el.className = el.classList.contains('err') ? 'err' : '';
    for (const [line, stage] of live) this.gutter.children[line - 1]?.classList.add('live', `s-${stage}`);
  }

  goTo(line, column = 1) {
    const start = this.lines.slice(0, line - 1).reduce((n, l) => n + l.length + 1, 0) + column - 1;
    this.area.focus();
    this.area.setSelectionRange(start, start);
    this.reveal(line);
  }

  reveal(line) {
    const y = (line - 1) * 19;
    const { scrollTop, clientHeight } = this.area;
    if (y < scrollTop + 19 || y > scrollTop + clientHeight - 57) this.area.scrollTop = y - clientHeight / 2;
  }
}
