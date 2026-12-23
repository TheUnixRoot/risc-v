// Pestaña del SoC: pantalla de 64×64, mandos, LEDs, interruptores, UART y monitor M-mode.
import { h, s, hex, num } from './util.js';

const SIDE = 64;
const FB_BASE = 0x40000000;
// Botones en el orden de los bits de INPUT_STATE y teclas que los accionan.
const BUTTONS = [
  { name: 'Arriba', label: '▲', cls: 'up', keys: ['KeyW', 'ArrowUp'] },
  { name: 'Abajo', label: '▼', cls: 'down', keys: ['KeyS', 'ArrowDown'] },
  { name: 'Izquierda', label: '◀', cls: 'left', keys: ['KeyA', 'ArrowLeft'] },
  { name: 'Derecha', label: '▶', cls: 'right', keys: ['KeyD', 'ArrowRight'] },
  { name: 'A (Espacio)', label: 'A', cls: 'action', keys: ['Space'] },
  { name: 'Start (Enter)', label: 'START', cls: 'start', keys: ['Enter', 'NumpadEnter'] },
];
const KEYS = new Map(BUTTONS.flatMap((b, bit) => b.keys.map((k) => [k, bit])));

// Segmentos a–g de un dígito de 24×42, y cuáles enciende cada cifra (bit 0 = a).
const SEGMENTS = ['M6 3H18', 'M20 5V19', 'M20 23V37', 'M6 39H18', 'M4 23V37', 'M4 5V19', 'M6 21H18'];
const DIGITS = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f, 0x77, 0x7c, 0x39, 0x5e, 0x79, 0x71];

const CAUSES = {
  0: 'instrucción no alineada', 1: 'fallo de búsqueda', 2: 'instrucción ilegal', 3: 'breakpoint',
  4: 'lectura no alineada', 5: 'fallo de lectura', 6: 'escritura no alineada', 7: 'fallo de escritura',
  11: 'ecall', 0x80000007: 'temporizador', 0x8000000b: 'externa (teclado o UART)',
};

/** Las cuatro cifras del display: decimal, o hexadecimal si el bit 31 está a 1. */
export function sevenSegDigits(value) {
  const v = value >>> 0;
  const text = v >= 0x80000000 ? (v & 0xffff).toString(16).padStart(4, '0') : String(v % 10000).padStart(4, v > 9999 ? '0' : ' ');
  return [...text].map((c) => (c === ' ' ? null : parseInt(c, 16)));
}

const flags = (value, names) => names.filter(([bit]) => value >>> bit & 1).map(([, n]) => n).join(' ') || '–';
const typing = (el) => el?.closest?.('input:not([type="checkbox"]), textarea, select, [contenteditable]');

/** Final de `log` que ocupa `bytes` en UTF-8. Un byte no válido llega como U+FFFD y cuenta uno. */
function lastBytes(log, bytes) {
  let at = log.length;
  while (at > 0 && bytes > 0) {
    const pair = at > 1 && log.codePointAt(at - 2) > 0xffff;
    at -= pair ? 2 : 1;
    const c = log.codePointAt(at);
    bytes -= c < 0x80 || c === 0xfffd ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return log.slice(at);
}

export class SocView {
  /**
   * io: { screen(since), buttons(mask), switches(mask), uart(texto), turbo() }
   */
  constructor(root, io) {
    this.root = root;
    this.io = io;
    this.version = null; // versión de la pantalla que se está mostrando
    this.pixels = new Uint8Array(SIDE * SIDE * 3);
    this.held = new Map(); // bit → conjunto de orígenes que lo mantienen pulsado
    this.sent = 0;
    this.wanted = null; // interruptores pedidos y aún sin confirmar
    this.unconfirmed = 0;
    this.pointer = false; // la última acción fue con el puntero
    this.fetching = null;
    this.stale = false;
    this.cursor = null;
    this.uartHidden = 0;
    this.tx = { log: '', total: 0 };
    root.append(h('div', { class: 'soc' },
      h('div', { class: 'soc-col screen-col' }, this.buildScreen(), this.buildPad()),
      h('div', { class: 'soc-col' }, this.buildGpio(), this.buildUart(), this.buildMonitor())));
    this.bindKeys();
    this.showFps(null);
  }

  // --- Construcción -----------------------------------------------------------

  buildScreen() {
    this.canvas = h('canvas', { width: SIDE, height: SIDE, role: 'img', 'aria-label': 'Pantalla de 64 por 64 píxeles' });
    this.ctx = this.canvas.getContext('2d', { alpha: false });
    this.image = this.ctx.createImageData(SIDE, SIDE);
    this.image.data.fill(255);
    this.gridBox = h('div', { class: 'fb-grid', hidden: true });
    this.marker = h('div', { class: 'fb-marker', hidden: true });
    this.stage = h('div', { class: 'stage', tabindex: 0, 'aria-label': 'Pantalla: con el foco aquí, WASD, flechas, Espacio y Enter accionan los mandos' },
      this.canvas, this.gridBox, this.marker);
    this.stage.addEventListener('pointermove', (e) => {
      const box = this.canvas.getBoundingClientRect();
      const at = (v, size) => Math.max(0, Math.min(SIDE - 1, Math.floor((v * SIDE) / size)));
      this.cursor = { x: at(e.clientX - box.left, box.width), y: at(e.clientY - box.top, box.height) };
      this.inspect();
    });
    this.stage.addEventListener('pointerleave', () => { this.cursor = null; this.inspect(); });
    this.turboBtn = h('button', { class: 'btn turbo', id: 'btn-turbo', title: 'Ejecuta a toda velocidad y muestra cada fotograma', onclick: (e) => { this.refocus(e); this.io.turbo(); } }, 'Modo Turbo Display');
    this.clock = h('select', { class: 'small', id: 'soc-clock', title: 'Ciclos simulados por segundo en modo turbo' },
      [['1', '1 MHz'], ['2', '2 MHz'], ['4', '4 MHz'], ['8', '8 MHz'], ['16', '16 MHz'], ['0', 'Sin límite']].map(([v, t]) => h('option', { value: v }, t)));
    this.clock.value = '8';
    const grid = h('input', { type: 'checkbox', id: 'fb-grid' });
    grid.addEventListener('change', () => { this.gridBox.hidden = !grid.checked; this.refocusAfterPointer(); });
    this.clock.addEventListener('change', () => this.refocusAfterPointer());
    this.fps = h('output', { class: 'fps mono' });
    this.info = h('p', { class: 'inspector mono' });
    this.inspect();
    return h('section', { class: 'card', 'aria-label': 'Pantalla' },
      h('div', { class: 'soc-bar' }, this.turboBtn, h('label', { class: 'inline' }, 'Reloj', this.clock), h('label', { class: 'inline' }, grid, 'Rejilla')),
      this.stage, this.info, this.fps);
  }

  buildPad() {
    this.padButtons = BUTTONS.map((b, bit) => {
      const el = h('button', { class: `pad ${b.cls}`, 'aria-label': b.name, 'aria-pressed': 'false', title: b.name }, b.label);
      // Con el puntero se comporta como un botón físico: pulsado mientras se mantiene.
      el.addEventListener('pointerdown', (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        el.setPointerCapture(e.pointerId);
        this.stage.focus({ preventScroll: true });
        this.press(bit, `p${e.pointerId}`);
      });
      for (const end of ['pointerup', 'pointercancel', 'lostpointercapture']) el.addEventListener(end, (e) => this.release(bit, `p${e.pointerId}`));
      el.addEventListener('contextmenu', (e) => e.preventDefault());
      // Con el teclado sobre el propio botón, Espacio y Enter lo accionan.
      el.addEventListener('keydown', (e) => {
        if (e.code !== 'Space' && e.code !== 'Enter') return;
        e.preventDefault();
        e.stopPropagation();
        if (!e.repeat) this.press(bit, e.code);
      });
      return el;
    });
    const [up, down, left, right, action, start] = this.padButtons;
    return h('section', { class: 'card pads', 'aria-label': 'Mandos' },
      h('div', { class: 'dpad' }, up, left, right, down),
      h('div', { class: 'pad-help muted' }, 'WASD o flechas', h('br'), 'A = Espacio', h('br'), 'Start = Enter'),
      h('div', { class: 'pad-actions' }, start, action));
  }

  buildGpio() {
    this.leds = Array.from({ length: 16 }, (_, i) => h('i', { class: `led ${i < 8 ? 'green' : 'amber'}`, title: `LED${i}` }));
    this.ledBox = h('div', { class: 'leds', role: 'img' }, [...this.leds].reverse());
    this.switches = Array.from({ length: 8 }, (_, i) => h('button', {
      class: 'sw', role: 'switch', 'aria-checked': 'false', 'aria-label': `Interruptor SW${i}`,
      onclick: (e) => {
        this.refocus(e);
        this.toggleSwitch(i);
      },
    }, h('i'), h('span', {}, `SW${i}`)));
    this.segments = Array.from({ length: 4 }, () => SEGMENTS.map((d) => s('path', { d })));
    this.display = s('svg', { class: 'seven', viewBox: '0 0 116 42', role: 'img' },
      this.segments.map((digit, i) => s('g', { transform: `translate(${i * 30.6} 0)` }, digit)));
    return h('section', { class: 'card gpio', 'aria-label': 'GPIO' },
      this.display,
      h('div', { class: 'gpio-rows' },
        h('div', { class: 'gpio-row' }, this.ledBox, h('div', { class: 'led-ends muted', 'aria-hidden': 'true' }, h('span', {}, 'LED15'), h('span', {}, 'LED0'))),
        h('div', { class: 'switches' }, [...this.switches].reverse())));
  }

  buildUart() {
    this.term = h('pre', { class: 'uart-out', tabindex: 0, 'aria-label': 'Salida de la UART' });
    this.uartIn = h('input', { type: 'text', 'aria-label': 'Texto para la UART', placeholder: 'Texto…', autocomplete: 'off', maxlength: 1000, spellcheck: 'false' });
    this.newline = h('input', { type: 'checkbox' });
    this.queued = h('span', { class: 'muted queued' });
    const form = h('form', { class: 'uart-in' }, this.uartIn,
      h('label', { class: 'inline', title: 'Añadir un salto de línea a cada envío' }, this.newline, '+ \\n'),
      h('button', { class: 'btn small' }, 'Enviar'));
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      const text = this.uartIn.value + (this.newline.checked ? '\n' : '');
      if (!text) return;
      this.uartIn.value = '';
      this.io.uart(text);
    });
    return h('section', { class: 'card uart', 'aria-label': 'Terminal UART' },
      h('div', { class: 'card-head' }, h('h3', {}, 'Terminal UART'), this.queued,
        h('button', { class: 'btn small', title: 'Ocultar la salida mostrada hasta ahora', onclick: (e) => { this.refocus(e); this.uartHidden = this.tx.total; this.renderUart(); } }, 'Limpiar')),
      this.term, form);
  }

  buildMonitor() {
    this.mon = {};
    const row = (id, label, title) => {
      this.mon[id] = [h('code', {}), h('span', { class: 'muted ellipsis' })];
      return h('div', { class: 'mon-row', title }, h('b', {}, label), ...this.mon[id]);
    };
    return h('section', { class: 'card', 'aria-label': 'Monitor M-mode y CLINT' },
      h('div', { class: 'card-head' }, h('h3', {}, 'M-mode y CLINT'), this.traps = h('span', { class: 'tag' })),
      h('div', { class: 'monitor' },
        row('mstatus', 'mstatus', 'MIE: interrupciones activadas. MPIE: valor de MIE antes del trap'),
        row('mie', 'mie', 'Interrupciones habilitadas'), row('mip', 'mip', 'Interrupciones pendientes'),
        row('mtvec', 'mtvec', 'Dirección del manejador'), row('mepc', 'mepc', 'Instrucción a la que vuelve mret'),
        row('mcause', 'mcause', 'Causa del último trap'), row('mtval', 'mtval', 'Dirección o instrucción que falló'),
        row('mtime', 'mtime', 'Ciclos desde el arranque'), row('mtimecmp', 'mtimecmp', 'La interrupción salta cuando mtime ≥ mtimecmp')));
  }

  // --- Mandos -----------------------------------------------------------------

  /** Tras un clic de ratón devuelve el foco a la pantalla, para poder seguir jugando. */
  refocus(e) { if (e.detail > 0) this.stage.focus({ preventScroll: true }); }

  /** Lo mismo para los controles que avisan con `change`, que no dice cómo se accionaron. */
  refocusAfterPointer() { if (this.pointer) this.stage.focus({ preventScroll: true }); }

  get active() { return !this.root.hidden; }

  bindKeys() {
    this.root.addEventListener('pointerdown', () => { this.pointer = true; }, true);
    this.root.addEventListener('keydown', () => { this.pointer = false; }, true);
    document.addEventListener('keydown', (e) => {
      const bit = KEYS.get(e.code);
      if (bit === undefined || !this.active || e.ctrlKey || e.metaKey || e.altKey) return;
      if (document.querySelector('dialog[open]')) return;
      // Solo con el foco en esta pestaña: nunca en el editor ni en otro panel.
      const el = document.activeElement;
      if (el && el !== document.body && !this.root.contains(el)) return;
      if (typing(el)) return;
      // Espacio y Enter siguen accionando el control que tenga el foco, y las flechas, el terminal.
      if (el?.matches?.('button, input') && bit >= 4) return;
      if (el === this.term && e.code.startsWith('Arrow')) return;
      e.preventDefault();
      if (!e.repeat) this.press(bit, e.code);
    });
    // Se suelta aunque el foco ya esté en otro sitio.
    document.addEventListener('keyup', (e) => {
      for (const bit of this.held.keys()) this.release(bit, e.code);
    });
    window.addEventListener('blur', () => this.releaseAll());
    document.addEventListener('visibilitychange', () => document.hidden && this.releaseAll());
  }

  press(bit, source) {
    if (!this.held.has(bit)) this.held.set(bit, new Set());
    this.held.get(bit).add(source);
    this.sendButtons();
  }

  release(bit, source) {
    const set = this.held.get(bit);
    if (!set?.delete(source)) return;
    if (!set.size) this.held.delete(bit);
    this.sendButtons();
  }

  releaseAll() {
    this.held.clear();
    this.sendButtons();
  }

  heldMask() {
    let mask = 0;
    for (const bit of this.held.keys()) mask |= 1 << bit;
    return mask;
  }

  /** Al reanudar: retroceder pudo devolver el programa a un momento con otros botones pulsados. */
  syncButtons() {
    if (this.soc) this.sent = this.soc.buttons;
    this.sendButtons();
  }

  sendButtons() {
    const mask = this.heldMask();
    if (mask === this.sent) return;
    this.sent = mask;
    this.paintButtons(mask);
    this.io.buttons(mask);
  }

  paintButtons(mask) {
    this.padButtons.forEach((el, bit) => el.setAttribute('aria-pressed', String(Boolean(mask >> bit & 1))));
  }

  switchMask() { return this.wanted ?? this.soc?.switches ?? 0; }

  /** Los clics seguidos se acumulan sobre lo pedido, sin esperar a la respuesta de cada uno. */
  toggleSwitch(i) {
    this.wanted = this.switchMask() ^ (1 << i);
    this.unconfirmed++;
    this.paintSwitches();
    this.io.switches(this.wanted).then(() => {
      if (--this.unconfirmed) return;
      this.wanted = null;
      this.paintSwitches();
    });
  }

  paintSwitches() {
    const mask = this.switchMask();
    this.switches.forEach((el, i) => el.setAttribute('aria-checked', String(Boolean(mask >> i & 1))));
  }

  // --- Pintado ----------------------------------------------------------------

  /** Estado completo recibido del servidor: la pantalla se pide aparte. */
  update(state) {
    this.setSoc(state.soc);
    this.refresh();
  }

  /** Pide la pantalla. Si llegan más avisos mientras se espera, se pide solo una vez más. */
  refresh() {
    this.stale = true;
    this.fetching ??= (async () => {
      try {
        while (this.stale) {
          this.stale = false;
          this.setScreen(await this.io.screen(this.version));
        }
      } catch { /* el error ya aparece en la operación principal */ } finally {
        this.fetching = null;
      }
    })();
    return this.fetching;
  }

  /** Dibuja la pantalla recibida. Devuelve si ha cambiado. */
  setScreen(fb) {
    if (!fb.dirty) return false;
    this.version = fb.version;
    const raw = atob(fb.pixels);
    const { data } = this.image;
    for (let i = 0, j = 0; i < raw.length; i += 3, j += 4) {
      data[j] = this.pixels[i] = raw.charCodeAt(i);
      data[j + 1] = this.pixels[i + 1] = raw.charCodeAt(i + 1);
      data[j + 2] = this.pixels[i + 2] = raw.charCodeAt(i + 2);
    }
    this.ctx.putImageData(this.image, 0, 0);
    if (this.cursor) this.inspect();
    return true;
  }

  inspect() {
    this.marker.hidden = !this.cursor;
    if (!this.cursor) {
      this.info.textContent = 'Pasa el ratón por la pantalla para ver cada píxel';
      return;
    }
    const { x, y } = this.cursor;
    Object.assign(this.marker.style, { left: `${(100 * x) / SIDE}%`, top: `${(100 * y) / SIDE}%` });
    const i = (y * SIDE + x) * 3;
    const color = [...this.pixels.subarray(i, i + 3)].map((c) => c.toString(16).padStart(2, '0')).join('').toUpperCase();
    this.info.textContent = `x ${x}, y ${y} · #${color} · ${hex(FB_BASE + (y * SIDE + x) * 4)}`;
  }

  setSoc(soc) {
    this.soc = soc;
    this.leds.forEach((el, i) => el.classList.toggle('on', Boolean(soc.leds >> i & 1)));
    this.ledBox.setAttribute('aria-label', `LEDs encendidos: ${this.leds.map((_, i) => i).filter((i) => soc.leds >> i & 1).join(', ') || 'ninguno'}`);
    this.paintSwitches();
    this.paintButtons(this.heldMask() | soc.buttons);
    const digits = sevenSegDigits(soc.seven_seg);
    digits.forEach((d, i) => this.segments[i].forEach((seg, b) => seg.classList.toggle('on', d != null && Boolean(DIGITS[d] >> b & 1))));
    this.display.setAttribute('aria-label', `Display: ${digits.map((d) => (d == null ? '' : d.toString(16))).join('')}`);
    this.tx = { log: soc.uart_tx_log, total: soc.uart_tx_total };
    this.renderUart();
    this.queued.textContent = soc.uart_rx_pending ? `${num(soc.uart_rx_pending)} B sin leer` : '';
    this.renderMonitor(soc);
  }

  /** El programa vuelve a empezar: lo que «Limpiar» ocultó ya no existe. */
  restarted() { this.uartHidden = 0; }

  renderUart() {
    // Oculto no tiene tamaño y perdería el seguimiento del final: se pinta al volver.
    if (!this.active) return;
    const fresh = this.tx.total - this.uartHidden;
    const text = this.uartHidden ? lastBytes(this.tx.log, fresh) : this.tx.log;
    if (this.term.textContent === text) return;
    const atEnd = this.term.scrollHeight - this.term.scrollTop - this.term.clientHeight < 30;
    this.term.textContent = text;
    if (atEnd) this.term.scrollTop = this.term.scrollHeight;
  }

  renderMonitor(soc) {
    const c = soc.m_csrs;
    const set = (id, value, note = '') => {
      const [code, span] = this.mon[id];
      code.textContent = value;
      span.textContent = span.title = note;
    };
    const IRQ = [[7, 'temporizador'], [11, 'externa']];
    set('mstatus', hex(c.mstatus), flags(c.mstatus, [[3, 'MIE'], [7, 'MPIE']]));
    set('mie', hex(c.mie), flags(c.mie, IRQ));
    set('mip', hex(c.mip), flags(c.mip, IRQ));
    set('mtvec', hex(c.mtvec), c.mtvec ? '' : 'sin manejador');
    set('mepc', hex(c.mepc));
    set('mcause', hex(c.mcause), soc.traps_taken ? CAUSES[c.mcause] ?? '' : '');
    set('mtval', hex(c.mtval));
    const time = BigInt(soc.clint.mtime);
    const cmp = BigInt(soc.clint.mtimecmp);
    set('mtime', num(time));
    if (cmp === 0xffffffffffffffffn) set('mtimecmp', 'máximo', 'sin programar');
    else set('mtimecmp', num(cmp), cmp > time ? `faltan ${num(cmp - time)}` : 'vencido');
    this.traps.textContent = `${num(soc.traps_taken)} ${soc.traps_taken === 1 ? 'trap atendido' : 'traps atendidos'}`;
  }

  // --- Modo turbo -------------------------------------------------------------

  /** Reloj elegido, en ciclos por milisegundo; infinito si no hay límite. */
  get cyclesPerMs() { return Number(this.clock.value) * 1000 || Infinity; }

  setTurbo(on) {
    this.turboBtn.textContent = on ? 'Detener Turbo' : 'Modo Turbo Display';
    this.turboBtn.classList.toggle('on', on);
    if (!on) this.root.classList.remove('live');
  }

  setEnabled(on) { this.turboBtn.setAttribute('aria-disabled', String(!on)); }

  showFps(sample) {
    this.fps.textContent = sample
      ? `${sample.fps.toFixed(0)} FPS · ${sample.cyclesPerFrame ? `${num(Math.round(sample.cyclesPerFrame))} ciclos/fotograma` : 'sin FB_COMMIT'} · ${(sample.hz / 1e6).toLocaleString('es-ES', { maximumFractionDigits: 1 })} MHz`
      : '– FPS';
  }
}
