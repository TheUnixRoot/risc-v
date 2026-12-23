// Inspección de L1I, L1D y L2, y tiempo medio de acceso (AMAT).
import { h, hex, num, pct } from './util.js';

const PAGE = 32;
const REPL = { lru: 'LRU', fifo: 'FIFO', random: 'aleatorio' };
const EMPTY = {
  l1i: 'L1I está desactivada: las búsquedas van directas al nivel siguiente.',
  l1d: 'L1D está desactivada: los datos van directos al nivel siguiente.',
  l2: 'L2 está desactivada: los fallos de L1 van directos a RAM con su propia penalización.',
};
const KIND = { fetch: 'búsqueda', load: 'lectura', store: 'escritura' };

export function describeCache(c) {
  const shape = c.num_sets === 1 ? `totalmente asociativa, ${c.ways} vías` : c.ways === 1 ? `directa, ${c.num_sets} conjuntos` : `${c.num_sets} conjuntos × ${c.ways} vías`;
  return `${num(c.num_sets * c.ways * c.line_size_bytes)} B · ${shape} · líneas de ${c.line_size_bytes} B`;
}

export class CacheView {
  constructor(root, { onEnable }) {
    this.box = h('div', { class: 'caches' });
    this.page = { l1i: 0, l1d: 0, l2: 0 };
    this.seen = {};
    this.onEnable = onEnable;
    root.append(this.box);
  }

  update(state) {
    this.state = state;
    // Al repintar se conservan el foco y el desplazamiento de cada tabla.
    const focus = document.activeElement?.dataset?.focus;
    const scroll = [...this.box.querySelectorAll('.sets')].map((e) => [e.dataset.focus, e.scrollTop, e.scrollLeft]);
    this.box.replaceChildren(this.amat(), this.card('l1i', 'L1I', 'instrucciones'), this.card('l1d', 'L1D', 'datos'), this.card('l2', 'L2', 'unificada'));
    const find = (id) => this.box.querySelector(`[data-focus="${id}"]`);
    for (const [id, top, left] of scroll) {
      const el = find(id);
      if (el) { el.scrollTop = top; el.scrollLeft = left; }
    }
    if (focus) {
      const same = find(focus);
      (same && !same.disabled ? same : find(focus.replace(/-\w+$/, '-sets')))?.focus({ preventScroll: true });
    }
  }

  /** Camino de un acceso: qué fracción llega a cada nivel y cuánto cuesta de media. */
  amat() {
    const { l1i, l1d, l2, amat } = this.state;
    const cycles = (x) => (x == null ? '–' : x.toLocaleString('es-ES', { minimumFractionDigits: 2, maximumFractionDigits: 2 }));
    const box = (title, big, small, cls = '') => h('div', { class: `level ${cls}` }, h('span', { class: 'muted' }, title), h('b', {}, big), h('small', { class: 'muted' }, small));
    const l1 = (c) => (c ? `${pct(c.hit_rate)} aciertos` : 'desactivada');
    const arrow = (text) => h('span', { class: 'arrow muted' }, h('span', {}, text), h('i', { 'aria-hidden': 'true' }, '→'));
    const misses = (l1i?.stats.misses ?? 0) + (l1d?.stats.misses ?? 0);
    return h('section', { class: 'cache amat', 'aria-label': 'Tiempo medio de acceso a memoria' },
      h('div', { class: 'cache-head' }, h('h2', {}, 'AMAT · tiempo medio de acceso'), h('span', { class: 'muted' }, 'ciclos por acceso')),
      h('div', { class: 'levels' },
        box('Instrucciones', cycles(amat.instruction), `L1I: ${l1(l1i)}`, 'f-off'),
        box('Datos', cycles(amat.data), `L1D: ${l1(l1d)}`, 'f-tag'),
        arrow(l1i || l1d ? `${num(misses)} fallos de L1` : 'todos los accesos'),
        l2 ? box('L2', cycles(l2.amat_cycles), `${pct(l2.hit_rate)} aciertos`, 'f-idx') : box('L2', '–', 'desactivada'),
        arrow(l2 ? `${num(l2.stats.misses)} fallos de L2` : ''),
        box('RAM', l2 ? `+${num(l2.config.ram_miss_penalty_cycles)}` : l1i || l1d ? `+${num((l1i ?? l1d).config.miss_penalty_cycles)}` : '0', 'ciclos por línea')));
  }

  card(key, name, what) {
    const c = this.state[key];
    const head = (...extra) => h('div', { class: 'cache-head' }, h('h2', {}, `${name} · ${what}`), ...extra);
    if (!c) {
      return h('section', { class: 'cache' }, head(),
        h('div', { class: 'empty' }, h('p', {}, EMPTY[key]),
          h('button', { class: 'btn', onclick: () => this.onEnable(key) }, `Activar ${name} y reiniciar`)));
    }
    const st = c.stats;
    const cost = key === 'l2' ? `${c.config.hit_penalty_cycles} ciclos por acceso, +${c.config.ram_miss_penalty_cycles} si va a RAM`
      : this.state.l2 ? 'los fallos van a L2' : `${c.config.miss_penalty_cycles} ciclos por fallo`;
    const policy = `${REPL[c.config.replacement]}${key !== 'l1i' ? ` · ${c.config.write_policy === 'write_back' ? 'write-back' : 'write-through'}` : ''} · ${cost}`;
    const part = (cls, n) => h('span', { class: cls, style: { width: st.accesses ? `${(100 * n) / st.accesses}%` : 0 } });
    return h('section', { class: 'cache' },
      head(h('span', { class: 'muted ellipsis', title: `${describeCache(c.config)} · ${policy}` }, describeCache(c.config))),
      h('div', { class: 'cache-body' },
        h('div', { class: 'meter', role: 'img', 'aria-label': `Tasa de aciertos ${pct(c.hit_rate)}` }, part('hit', st.hits), part('miss', st.misses)),
        h('div', { class: 'meter-legend' },
          h('span', {}, h('b', {}, pct(c.hit_rate)), ` aciertos  (${num(st.hits)} de ${num(st.accesses)})`),
          h('span', { class: 'muted' }, `${num(st.misses)} fallos · ${num(st.evictions)} desalojos · ${num(st.writebacks)} write-backs`)),
        this.lastAccess(c),
        this.table(key, c)));
  }

  lastAccess(c) {
    const a = c.last_access;
    if (!a) return h('p', { class: 'muted' }, 'Sin accesos todavía.');
    const bits = (a.address >>> 0).toString(2).padStart(32, '0');
    const cls = (i) => (i < c.tag_bits ? 'f-tag' : i < c.tag_bits + c.index_bits ? 'f-idx' : 'f-off');
    return h('div', {},
      h('div', { class: 'fields' },
        h('span', {}, `Último acceso: ${KIND[a.kind]} de `, h('code', { class: 'mono' }, hex(a.address)), ` (ciclo ${num(a.cycle)})`),
        h('span', { class: `verdict ${a.hit ? 'hit' : 'miss'}` }, a.hit ? 'ACIERTO' : `FALLO +${a.stall_cycles}`),
        a.evicted_tag != null && h('span', { class: 'verdict evict' }, `desaloja ${hex(a.evicted_tag, 1)}${a.writeback ? ' con write-back' : ''}`)),
      h('div', { class: 'addr', 'aria-hidden': 'true' }, [...bits].map((b, i) => h('i', { class: cls(i) }, b))),
      h('div', { class: 'fields' },
        h('span', { class: 'f-tag' }, `Tag (${c.tag_bits} bits) `, h('b', {}, hex(a.tag, 1))),
        h('span', { class: 'f-idx' }, `Index (${c.index_bits} bits) `, h('b', {}, String(a.index))),
        h('span', { class: 'f-off' }, `Offset (${c.offset_bits} bits) `, h('b', {}, String(a.offset)))));
  }

  table(key, c) {
    const { ways, num_sets: sets } = c.config;
    const a = c.last_access;
    const pages = Math.ceil(sets / PAGE);
    // La página sigue al último acceso, salvo que el usuario la haya cambiado después.
    const stamp = a && `${a.cycle}:${a.address}`;
    if (stamp !== this.seen[key]) {
      this.seen[key] = stamp;
      this.page[key] = a ? Math.floor(a.index / PAGE) : 0;
    }
    const page = Math.min(this.page[key], pages - 1);
    const digits = Math.ceil(c.tag_bits / 4);
    const head = h('tr', {}, h('th', {}, 'Set'));
    for (let w = 0; w < ways; w++) {
      head.append(h('th', { class: 'way-start', title: 'Valid' }, ways > 1 ? `V${w}` : 'V'), h('th', { title: 'Dirty' }, 'D'), h('th', {}, 'Tag'),
        c.config.replacement === 'random'
          ? h('th', { title: 'Antigüedad de uso: 0 = más reciente. Con el conjunto lleno, la víctima se elige al azar' }, 'Uso')
          : h('th', { title: 'Orden de reemplazo: 0 = más reciente; el mayor es la próxima víctima' }, c.config.replacement === 'fifo' ? 'FIFO' : 'LRU'));
    }
    const rows = [];
    for (let i = page * PAGE; i < Math.min(sets, (page + 1) * PAGE); i++) {
      const row = h('tr', {}, h('td', { class: 'set' }, String(i)));
      for (let w = 0; w < ways; w++) {
        const l = c.lines[i * ways + w];
        const last = a && a.index === i && a.way === w;
        const mark = !last ? '' : a.hit ? ' last-hit' : a.evicted_tag != null ? ' last-evict' : ' last-miss';
        const v = l.valid ? 'v' : '';
        row.append(
          h('td', { class: `way-start ${v}${mark}` }, l.valid ? '1' : '0'),
          h('td', { class: `${l.dirty ? 'dirty' : v}${mark}` }, l.dirty ? '1' : '0'),
          h('td', { class: v + mark }, l.valid ? hex(l.tag, digits).slice(2) : '–'),
          h('td', { class: v + mark }, l.valid ? String(l.lru_rank) : '–'));
      }
      rows.push(row);
    }
    const go = (d) => { this.page[key] = page + d; this.update(this.state); };
    return h('div', {},
      h('div', { class: 'sets', tabindex: 0, 'data-focus': `${key}-sets` }, h('table', {}, h('thead', {}, head), h('tbody', {}, rows))),
      pages > 1 && h('div', { class: 'pager' },
        h('button', { class: 'btn small', 'data-focus': `${key}-prev`, disabled: page === 0, onclick: () => go(-1) }, '‹ Anteriores'),
        h('span', { class: 'muted' }, `Conjuntos ${page * PAGE}–${Math.min(sets, (page + 1) * PAGE) - 1} de ${sets}`),
        h('button', { class: 'btn small', 'data-focus': `${key}-next`, disabled: page === pages - 1, onclick: () => go(1) }, 'Siguientes ›')));
  }
}
