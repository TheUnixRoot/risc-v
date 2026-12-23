// Diagrama SVG del camino de datos, registros intermedios y predictor.
import { h, s, hex, shortHex, reg } from './util.js';

const STAGES = ['IF', 'ID', 'EX', 'MEM', 'WB'];
// Límites de cada columna; los registros intermedios quedan centrados en ellos.
const X = [0, 236, 520, 836, 1040, 1240];
const TOP = 78;
const HEIGHT = 548;
const CAUSE = {
  startup: 'llenándose', data: 'burbuja: datos', control: 'burbuja: salto',
  cache_i: 'burbuja: L1I', cache_d: 'burbuja: L1D',
  trap: 'burbuja: trap', idle: 'burbuja: WFI',
};
const PREDICTORS = { always_not_taken: 'siempre no tomado', one_bit: '1 bit', two_bit_saturating: '2 bits', btb_two_bit: 'BTB + 2 bits' };

// id, etapa que lo colorea, trazado
const WIRES = [
  ['pc-imem', 'IF', 'M72 290H106'],
  ['pc-add', 'IF', 'M86 290V186H112'],
  ['add-pc', 'IF', 'M150 172V140H20V290H28'],
  ['imem-lat', 'IF', 'M206 290H222'],
  ['lat-ctl', 'ID', 'M250 178H310'],
  ['lat-rf', 'ID', 'M250 270H290'],
  ['lat-imm', 'ID', 'M250 409H296'],
  ['ctl-lat', 'ID', 'M420 178H506'],
  ['rf-a', 'ID', 'M410 262H506'],
  ['rf-b', 'ID', 'M410 322H506'],
  ['imm-lat', 'ID', 'M404 409H506'],
  ['a-mux', 'EX', 'M534 262H560'],
  ['b-mux', 'EX', 'M534 332H560'],
  ['muxa-alu', 'EX', 'M584 268H640'],
  ['b-src', 'EX', 'M584 346H590V334H602'],
  ['imm-mux', 'EX', 'M534 409H594V360H602'],
  ['src-alu', 'EX', 'M626 346H640'],
  ['b-store', 'EX', 'M590 346V420H822'],
  ['alu-br', 'EX', 'M690 254V206'],
  ['alu-lat', 'EX', 'M730 308H822'],
  ['lat-mem', 'MEM', 'M850 308H888'],
  ['lat-data', 'MEM', 'M850 420H868V346H888'],
  ['mem-lat', 'MEM', 'M992 308H1026'],
  ['lat-byp', 'MEM', 'M870 308V392H1010V346H1026'],
  ['lat-wb', 'WB', 'M1054 308H1100'],
  ['wb-rf', 'WB', 'M1126 308H1206V528H270V340H290'],
];
const BRANCH = 'M690 166V112H52V262';
const FWD_EX = 'M836 400V452H';
const FWD_MEM = 'M1150 308V492H';

const CHARS = [23, 28, 32, 20, 19];
const cut = (t, n) => (t.length > n ? t.slice(0, n - 1) + '…' : t);

function box(id, x, y, w, height, lines, stage) {
  return s('g', { id: `dp-${id}`, class: `s-${stage}` },
    s('rect', { class: 'box', x, y, width: w, height, rx: 6 }),
    lines.map((t, i) => s('text', { class: 'cap', x: x + w / 2, y: y + height / 2 + 5 + (i - (lines.length - 1) / 2) * 17, 'text-anchor': 'middle' }, t)));
}
const mux = (id, x, y, stage) => s('g', { id: `dp-${id}`, class: `s-${stage}` },
  s('path', { class: 'box', d: `M${x} ${y}l24 12v36l-24 12z` }),
  s('text', { class: 'cap', x: x + 12, y: y + 34, 'text-anchor': 'middle' }, 'M'));

function build() {
  const fwd = (id, d) => s('path', { id: `dp-${id}`, class: `fwd s-${id.startsWith('ex') ? 'EX' : 'MEM'}`, d, 'marker-end': 'url(#arrow-f)' });
  return s('svg', { class: 'datapath', viewBox: `0 0 1240 ${HEIGHT}`, role: 'img', 'aria-label': 'Camino de datos del pipeline' },
    s('defs', {},
      ['arrow', 'arrow-f'].map((id) => s('marker', { id, viewBox: '0 0 8 8', refX: 7, refY: 4, markerWidth: id === 'arrow' ? 5 : 4, markerHeight: id === 'arrow' ? 5 : 4, orient: 'auto' },
        s('path', { d: 'M0 0 8 4 0 8z' })))),
    STAGES.map((st, i) => s('g', { class: `s-${st}` },
      s('rect', { id: `col-${st}`, class: 'col', x: X[i], y: 0, width: X[i + 1] - X[i], height: HEIGHT }),
      s('text', { class: 'stage', x: X[i] + 14, y: 26 }, st),
      s('text', { id: `pc-${st}`, class: 'cap', x: X[i] + (st === 'MEM' ? 62 : 48), y: 25 }),
      s('text', { id: `text-${st}`, class: 'itext', x: X[i] + 14, y: 48 }),
      s('g', { id: `badge-${st}`, class: 'badge', transform: `translate(${X[i] + 12} 57)` },
        s('rect', { width: 116, height: 20, rx: 4 }), s('text', { x: 58, y: 15, 'text-anchor': 'middle' })))),
    s('path', { id: 'dp-branch', class: 'wire s-EX', d: BRANCH, 'marker-end': 'url(#arrow)' }),
    s('path', { id: 'dp-branch-id', class: 'wire s-ID', d: 'M365 158V126H60V262', 'marker-end': 'url(#arrow)' }),
    WIRES.map(([id, st, d]) => s('path', { id: `w-${id}`, class: `wire s-${st}`, d, 'marker-end': 'url(#arrow)' })),
    fwd('ex1', `${FWD_EX}548V286H558`), fwd('ex2', `${FWD_EX}548V320H558`),
    fwd('mem1', `${FWD_MEM}541V276H558`), fwd('mem2', `${FWD_MEM}541V348H558`),
    s('text', { id: 'fwd-ex', class: 'fwd-label s-EX', x: 640, y: 446 }, 'EX→EX'),
    s('text', { id: 'fwd-mem', class: 'fwd-label s-MEM', x: 640, y: 486 }, 'MEM→EX'),
    box('pc', 28, 264, 44, 52, ['PC'], 'IF'),
    box('add', 112, 172, 76, 30, ['PC + 4'], 'IF'),
    box('imem', 106, 236, 100, 108, ['Memoria de', 'instrucciones'], 'IF'),
    box('ctl', 310, 158, 110, 40, ['Control'], 'ID'),
    box('haz', 268, 90, 224, 26, ['Detección de riesgos'], 'ID'),
    box('rf', 290, 236, 120, 130, ['Banco de', 'registros'], 'ID'),
    box('imm', 296, 390, 108, 38, ['Inmediato'], 'ID'),
    mux('muxa', 560, 238, 'EX'), mux('muxb', 560, 316, 'EX'), mux('muxs', 602, 316, 'EX'),
    s('g', { id: 'dp-alu', class: 's-EX' },
      s('path', { class: 'box', d: 'M640 236l90 38v68l-90 38v-56l18-16-18-16z' }),
      s('text', { class: 'cap', x: 696, y: 313, 'text-anchor': 'middle' }, 'ALU')),
    box('br', 640, 166, 100, 40, ['Saltos'], 'EX'),
    box('dmem', 888, 262, 104, 108, ['Memoria de', 'datos'], 'MEM'),
    mux('muxw', 1100, 278, 'WB'),
    ['IF/ID', 'ID/EX', 'EX/MEM', 'MEM/WB'].map((name, i) => s('g', { id: `lat-${i}`, class: `latch s-${STAGES[i]}` },
      s('rect', { x: X[i + 1] - 14, y: TOP + 74, width: 28, height: 324, rx: 4 }),
      s('text', { transform: `translate(${X[i + 1] + 5} ${TOP + 236}) rotate(-90)`, 'text-anchor': 'middle' }, name))),
    [['v-imem', 156, 364, 'middle'], ['v-rs1', 414, 254], ['v-rs2', 414, 314], ['v-imm', 410, 401],
      ['v-a', 634, 226, 'end'], ['v-b', 636, 402], ['v-store', 710, 437], ['v-res', 735, 299], ['v-taken', 746, 190],
      ['v-addr', 940, 253, 'middle'], ['v-data', 940, 388, 'middle'], ['v-wb', 1130, 297], ['v-rd', 1130, 330]]
      .map(([id, x, y, anchor]) => s('text', { id, class: 'val', x, y, 'text-anchor': anchor })));
}

export class PipelineView {
  constructor(root) {
    this.root = root;
    this.svg = build();
    this.notes = h('div', { class: 'notes', 'aria-live': 'off' });
    this.latches = h('div', { class: 'latches' });
    this.predictor = h('div', { class: 'predictor' });
    root.append(this.svg, this.notes, this.latches, this.predictor);
    this.el = (id) => this.svg.querySelector(`#${id}`);
  }

  on(id, active) { this.el(id).classList.toggle('on', Boolean(active)); }
  text(id, value) {
    const el = this.el(id);
    el.textContent = value ?? '';
    el.classList.toggle('on', value != null);
  }

  update(state) {
    const p = state.pipeline ?? this.fakeSingle(state);
    const single = !state.pipeline;
    const by = Object.fromEntries(p.stages.map((x) => [x.stage, x]));
    // Una etapa «trabaja» si completa su instrucción en este ciclo.
    const works = (st) => by[st].state === st;

    STAGES.forEach((st, i) => {
      const v = by[st];
      const alert = v.state && v.state !== st;
      const col = this.el(`col-${st}`);
      col.classList.toggle('on', works(st));
      const waits = v.state === 'WAIT';
      col.classList.toggle('alert', Boolean(alert) && !waits);
      this.el(`pc-${st}`).textContent = v.pc == null ? '' : hex(v.pc);
      const label = this.el(`text-${st}`);
      label.textContent = v.text ? cut(v.text.replace(/0x([0-9a-f]{8}) <(.+)>/, '<$2>'), CHARS[i]) : (state.tick === 0 ? '' : CAUSE[v.bubble] ?? '');
      label.classList.toggle('empty', !v.text);
      const badge = this.el(`badge-${st}`);
      badge.style.display = alert ? '' : 'none';
      badge.classList.toggle('wait', waits);
      badge.lastChild.textContent = waits ? 'WFI' : alert ? v.state.replace('_', ' ') : '';
    });

    const [lIf, lId, lEx] = p.latches ?? [];
    const inId = works('ID') && lId?.valid ? lId : null;
    const inEx = works('EX') && lEx?.valid ? lEx : null;
    const ctl = inEx?.control;
    const active = {
      'pc-imem': works('IF'), 'pc-add': works('IF'), 'add-pc': works('IF') && !p.redirect, 'imem-lat': works('IF'),
      'lat-ctl': works('ID'), 'lat-rf': inId && (inId.rs1 != null || inId.rs2 != null), 'lat-imm': inId?.control?.alu_src_imm,
      'ctl-lat': works('ID'), 'rf-a': inId?.rs1 != null, 'rf-b': inId?.rs2 != null, 'imm-lat': inId?.control?.alu_src_imm,
      'a-mux': inEx?.rs1 != null && !p.forwards.some((f) => f.operand === 1),
      'b-mux': inEx?.rs2 != null && !p.forwards.some((f) => f.operand === 2),
      'imm-mux': ctl?.alu_src_imm, 'muxa-alu': inEx?.rs1 != null, 'src-alu': inEx && (ctl.alu_src_imm || inEx.rs2 != null),
      'b-src': inEx?.rs2 != null && !ctl.alu_src_imm,
      'b-store': ctl?.mem_write, 'alu-br': ctl?.branch || ctl?.jump, 'alu-lat': inEx && ctl.reg_write || ctl?.mem_write,
      'lat-mem': p.mem, 'lat-data': p.mem?.store, 'mem-lat': p.mem && !p.mem.store && works('MEM'),
      'lat-byp': works('MEM') && !p.mem, 'lat-wb': p.wb, 'wb-rf': p.wb,
    };
    for (const [id] of WIRES) this.on(`w-${id}`, active[id]);
    for (const i of [0, 1, 2, 3]) this.on(`lat-${i}`, !single && p.latches[i].valid);
    for (const [id, st] of [['pc', 'IF'], ['add', 'IF'], ['imem', 'IF'], ['ctl', 'ID'], ['rf', 'ID']]) this.on(`dp-${id}`, works(st));
    this.on('dp-imm', active['lat-imm']);
    this.on('dp-alu', inEx);
    this.on('dp-muxa', active['muxa-alu']);
    this.on('dp-muxb', inEx?.rs2 != null);
    this.on('dp-muxs', active['src-alu']);
    // Con BTB, un salto que se predice tomado en IF no sigue por PC + 4.
    const btb = lIf?.valid && works('IF') && lIf.predicted_next !== ((lIf.pc + 4) >>> 0);
    this.el('dp-add').lastChild.textContent = btb ? 'BTB' : 'PC + 4';
    this.on('dp-br', active['alu-br']);
    this.on('dp-dmem', p.mem);
    this.on('dp-muxw', p.wb);
    this.on('dp-branch', p.redirect?.stage === 'EX');
    this.on('dp-branch-id', p.redirect?.stage === 'ID');
    this.el('dp-haz').classList.toggle('alert', Boolean(p.data_stall));

    for (const [prefix, kind] of [['ex', 'EX_EX'], ['mem', 'MEM_EX']]) {
      const used = p.forwards.filter((f) => f.kind === kind);
      for (const n of [1, 2]) this.on(`dp-${prefix}${n}`, used.some((f) => f.operand === n));
      this.on(`fwd-${prefix}`, used.length);
    }

    const io = (c) => (c?.last_access?.cycle === state.cycle ? (c.last_access.hit ? 'acierto' : 'fallo') : null);
    this.text('v-imem', works('IF') || by.IF.state === 'STALL_CACHE' ? io(state.l1i) && `L1I: ${io(state.l1i)}` : null);
    this.text('v-rs1', inId?.rs1 != null && inId.rs1_value != null ? shortHex(inId.rs1_value) : null);
    this.text('v-rs2', inId?.rs2 != null && inId.rs2_value != null ? shortHex(inId.rs2_value) : null);
    this.text('v-imm', inId?.control?.alu_src_imm && inId.imm != null ? shortHex(inId.imm) : null);
    this.text('v-a', inEx?.rs1 != null && p.ex ? shortHex(p.ex.a) : null);
    this.text('v-b', active['src-alu'] && p.ex ? shortHex(p.ex.b) : null);
    this.text('v-store', ctl?.mem_write && inEx.store_value != null ? `dato ${shortHex(inEx.store_value)}` : null);
    this.text('v-res', active['alu-lat'] && p.ex ? shortHex(p.ex.result) : null);
    this.text('v-taken', ctl?.branch && p.ex ? (p.ex.taken ? 'tomado' : 'no tomado') : null);
    this.text('v-addr', p.mem?.address != null ? shortHex(p.mem.address) : null);
    this.text('v-data', p.mem?.value != null ? `${p.mem.store ? '←' : '→'} ${shortHex(p.mem.value)}` : null);
    this.text('v-wb', p.wb ? shortHex(p.wb.value) : null);
    this.text('v-rd', p.wb ? `→ ${reg(p.wb.reg)}` : null);

    this.notes.replaceChildren(...this.describe(state, p, single));
    this.latches.replaceChildren(...(single ? [] : p.latches).map((l, i) => this.latchCard(l, i)));
    this.predictor.replaceChildren(...this.predictorTable(p.predictor));
  }

  describe(state, p, single) {
    const note = (cls, ...c) => h('span', { class: `note ${cls}` }, ...c);
    const code = (t) => h('code', {}, t);
    const out = [];
    if (state.halt) out.push(note(state.halt.reason === 'trap' ? 's-FLUSH' : 's-WB', state.halt.message));
    if (single) {
      out.push(note('', 'Modo monociclo: cada paso ejecuta una instrucción completa.'));
      const stall = state.last_instruction?.stall_cycles;
      if (stall) out.push(note('s-FLUSH', `Fallo de caché: +${stall} ciclos`));
      return out;
    }
    if (state.tick === 0) out.push(note('', 'Pulsa F10 para avanzar un ciclo.'));
    for (const f of p.forwards) {
      out.push(note(f.kind === 'EX_EX' ? 's-EX' : 's-MEM', f.kind === 'EX_EX' ? 'EX→EX: ' : 'MEM→EX: ', code(`${reg(f.reg)} = ${hex(f.value)}`), ` al operando ${f.operand}`));
    }
    if (p.data_stall) {
      out.push(note('s-FLUSH', p.data_stall.load_use ? 'STALL load-use: ' : 'STALL por riesgo RAW: ', code(reg(p.data_stall.reg)), ' aún no está disponible'));
    }
    if (p.redirect) {
      out.push(p.redirect.stage === 'WB'
        ? note('s-FLUSH', `${p.redirect.target === state.soc.m_csrs.mtvec ? 'TRAP: entra en el manejador' : 'MRET: vuelve'} en `, code(hex(p.redirect.target)))
        : p.redirect.stage === 'EX' ? note('s-FLUSH', 'FLUSH: el salto resuelto en EX va a ', code(hex(p.redirect.target)))
        : note('s-ID', 'Salto predicho tomado en ID hacia ', code(hex(p.redirect.target))));
    }
    if (p.stages.some((x) => x.state === 'WAIT')) out.push(note('s-WAIT', 'WFI: el procesador duerme hasta que llegue una interrupción'));
    const waiting = p.stages.find((x) => x.state === 'STALL_CACHE');
    if (waiting) out.push(note('s-FLUSH', waiting.stage === 'IF' ? 'IF espera a L1I' : 'Pipeline congelado: MEM espera a L1D'));
    return out;
  }

  latchCard(l, i) {
    const rows = [];
    const add = (k, v) => v != null && rows.push(h('dt', {}, k), h('dd', { title: v }, v));
    if (l.valid) {
      add('PC', hex(l.pc));
      add('Instr.', l.text.replace(/0x[0-9a-f]{8} </, '<'));
      if (i === 0) add('PC previsto', hex(l.predicted_next));
      if (i === 1) {
        if (l.rs1 != null) add(`rs1 (${reg(l.rs1)})`, hex(l.rs1_value));
        if (l.rs2 != null) add(`rs2 (${reg(l.rs2)})`, hex(l.rs2_value));
        if (l.control.alu_src_imm) add('Inmediato', String(l.imm));
      }
      if (i === 2) {
        add('ALU', hex(l.alu_result));
        add('Dato a escribir', l.store_value == null ? null : hex(l.store_value));
        if (l.branch_taken != null) add('Tomado', l.branch_taken ? 'sí' : 'no');
      }
      if (i === 3) add('Valor', l.write_value == null ? null : hex(l.write_value));
      if (i > 0 && l.rd != null) add('rd', reg(l.rd));
      if (i > 0) {
        const c = l.control;
        const names = { reg_write: 'RegWrite', mem_read: 'MemRead', mem_write: 'MemWrite', branch: 'Branch', jump: 'Jump', alu_src_imm: 'ALUSrc' };
        const set = Object.entries(names).filter(([k]) => c[k] && !(k === 'alu_src_imm' && i > 1)).map(([, n]) => n);
        add('Control', set.join(' ') || '–');
      }
      add('Excepción', l.trap);
    }
    return h('section', { class: `latch-card s-${STAGES[i]}${l.valid ? ' on' : ''}` },
      h('h3', {}, l.name),
      l.valid ? h('dl', { class: 'kv' }, rows) : h('span', { class: 'muted' }, CAUSE[l.bubble] ?? 'vacío'));
  }

  predictorTable(pred) {
    if (!pred?.entries.length || pred.kind === 'always_not_taken') return [];
    const states = pred.kind === 'one_bit' ? ['no tomado', 'tomado'] : ['no tomado (fuerte)', 'no tomado (débil)', 'tomado (débil)', 'tomado (fuerte)'];
    return [
      h('h3', {}, `Predictor: ${PREDICTORS[pred.kind]}`),
      h('table', { class: 'plain' },
        h('tr', {}, h('th', {}, 'Salto'), h('th', {}, 'Contador'), h('th', {}, 'Predice'), pred.kind === 'btb_two_bit' && h('th', {}, 'Destino (BTB)')),
        pred.entries.slice(0, 24).map((e) => h('tr', {},
          h('td', {}, hex(e.pc)), h('td', {}, String(e.counter)), h('td', {}, states[e.counter]),
          pred.kind === 'btb_two_bit' && h('td', {}, e.target == null ? '–' : hex(e.target))))),
    ];
  }

  /** En monociclo la misma instrucción recorre las cinco etapas en un solo paso. */
  fakeSingle(state) {
    const i = state.last_instruction;
    // Solo se conoce la instrucción ya ejecutada: sus señales salen de la codificación. Los
    // operandos no se muestran, porque el banco de registros ya contiene el resultado.
    const raw = i?.raw ?? 0;
    const op = raw & 0x7f;
    const is = (...codes) => codes.includes(op);
    const control = {
      mem_read: is(0x03), mem_write: is(0x23), branch: is(0x63), jump: is(0x6f, 0x67),
      alu_src_imm: is(0x03, 0x13, 0x17, 0x23, 0x37, 0x67, 0x6f), reg_write: state.register_write != null,
    };
    const l = {
      valid: i != null, control,
      rs1: is(0x03, 0x13, 0x23, 0x33, 0x63, 0x67) ? (raw >>> 15) & 31 : null,
      rs2: is(0x23, 0x33, 0x63) ? (raw >>> 20) & 31 : null,
    };
    return {
      stages: STAGES.map((stage) => ({ stage, state: i ? stage : null, pc: i?.pc ?? null, text: i?.text ?? null, bubble: null })),
      forwards: [], latches: [{ valid: false }, l, l, l], redirect: null, data_stall: null, ex: null,
      mem: is(0x03, 0x23) ? { store: is(0x23) } : null,
      wb: state.register_write ? { reg: state.register_write.reg, value: state.register_write.new } : null, predictor: null,
    };
  }
}
