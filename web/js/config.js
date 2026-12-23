// Diálogo de configuración del hardware.
import { $, h, num } from './util.js';

const pow2 = (from, to) => { const out = []; for (let v = from; v <= to; v *= 2) out.push(v); return out; };
const PREDICTORS = [['always_not_taken', 'Siempre no tomado'], ['one_bit', '1 bit'], ['two_bit_saturating', '2 bits'], ['btb_two_bit', 'BTB + 2 bits']];

export function summary(c) {
  if (c.mode === 'single') return ['Monociclo', c.l1i.enabled && 'L1I', c.l1d.enabled && 'L1D', c.l2.enabled && 'L2'].filter(Boolean).join(' · ');
  const pred = { always_not_taken: null, one_bit: '1 bit', two_bit_saturating: '2 bits', btb_two_bit: 'BTB' }[c.branch_predictor];
  return ['Pipeline', c.forwarding ? 'Forwarding' : 'Sin forwarding', pred, c.l1i.enabled && 'L1I', c.l1d.enabled && 'L1D', c.l2.enabled && 'L2'].filter(Boolean).join(' · ');
}

const select = (name, options, value) => {
  const el = h('select', { name }, options.map((o) => (Array.isArray(o) ? h('option', { value: o[0] }, o[1]) : h('option', { value: o }, num(o)))));
  // Un valor fijado por la API puede no estar en la lista: se añade para no perderlo.
  if (![...el.options].some((o) => o.value === String(value))) el.append(h('option', { value }, String(value)));
  el.value = String(value);
  return el;
};
const field = (label, control, cls = '') => h('label', { class: `field ${cls}` }, h('span', {}, label), control);

function cacheFields(key, title, c) {
  const enabled = h('input', { type: 'checkbox', name: `${key}.enabled` });
  enabled.checked = c.enabled;
  const size = h('p', { class: 'size' });
  const cycles = (label, name) => field(label, h('input', { type: 'number', name: `${key}.${name}`, min: 0, max: 1000, required: true, value: c[name] }));
  const set = h('fieldset', {}, h('legend', {}, title),
    field('Activada', enabled, 'switch'),
    field('Conjuntos', select(`${key}.num_sets`, pow2(1, 1024), c.num_sets)),
    field('Vías por conjunto', select(`${key}.ways`, pow2(1, 64), c.ways)),
    field('Tamaño de línea (B)', select(`${key}.line_size_bytes`, pow2(4, 256), c.line_size_bytes)),
    field('Reemplazo', select(`${key}.replacement`, [['lru', 'LRU'], ['fifo', 'FIFO'], ['random', 'Aleatorio']], c.replacement)),
    key !== 'l1i' && field('Escritura', select(`${key}.write_policy`, [['write_back', 'Write-back'], ['write_through', 'Write-through']], c.write_policy)),
    key === 'l1d' && field('Al fallar una escritura', select(`${key}.write_allocate`, [['true', 'Traer la línea'], ['false', 'Solo escribir']], c.write_allocate)),
    key === 'l2' ? [cycles('Acceso a L2 (ciclos)', 'hit_penalty_cycles'), cycles('Línea de RAM (ciclos)', 'ram_miss_penalty_cycles')]
      : cycles('Penalización (ciclos)', 'miss_penalty_cycles'),
    size);
  const update = () => {
    const v = (n) => Number(set.querySelector(`[name="${key}.${n}"]`).value);
    const [sets, ways, line] = [v('num_sets'), v('ways'), v('line_size_bytes')];
    const kind = sets === 1 ? 'totalmente asociativa' : ways === 1 ? 'correspondencia directa' : `asociativa de ${ways} vías`;
    size.textContent = `Capacidad: ${num(sets * ways * line)} B, ${kind}`;
    set.classList.toggle('off', !enabled.checked);
  };
  set.addEventListener('change', update);
  update();
  return set;
}

/** Abre el diálogo. `apply(config)` debe lanzar un error si el servidor la rechaza. */
export function openConfig(config, apply) {
  const dlg = $('config-dialog');
  const error = h('span', { class: 'form-error', role: 'alert' });
  const forwarding = h('input', { type: 'checkbox', name: 'forwarding' });
  forwarding.checked = config.forwarding;
  const misaligned = h('input', { type: 'checkbox', name: 'allow_misaligned' });
  misaligned.checked = config.allow_misaligned;
  const mode = select('mode', [['pipeline', 'Pipeline de 5 etapas'], ['single', 'Monociclo']], config.mode);
  const pipe = h('fieldset', {}, h('legend', {}, 'Riesgos y saltos'),
    field('Forwarding', forwarding),
    field('Predictor de saltos', select('branch_predictor', PREDICTORS, config.branch_predictor)),
    h('p', { class: 'hint' }, 'Un salto mal predicho cuesta 2 ciclos. Con 1 o 2 bits, un tomado acertado cuesta 1; con BTB, ninguno.'));
  const syncMode = () => { pipe.disabled = mode.value === 'single'; pipe.classList.toggle('off', pipe.disabled); };
  mode.addEventListener('change', syncMode);
  syncMode();

  const form = h('form', { method: 'dialog' },
    h('div', { class: 'dlg-head' }, h('h2', { id: 'config-title' }, 'Configuración del hardware')),
    h('div', { class: 'dlg-body' },
      h('div', { class: 'cols' },
        h('fieldset', {}, h('legend', {}, 'Procesador'), field('Modo', mode), field('Permitir accesos no alineados', misaligned)),
        pipe),
      h('div', { class: 'cols' }, cacheFields('l1i', 'L1I · instrucciones', config.l1i), cacheFields('l1d', 'L1D · datos', config.l1d)),
      h('div', { class: 'cols' }, cacheFields('l2', 'L2 · unificada', config.l2),
        h('p', { class: 'hint' }, 'Con L2 activada, un fallo de L1 cuesta el acceso a L2 y, si tampoco está allí, además traer la línea de RAM. La penalización propia de cada L1 deja de usarse.'))),
    h('div', { class: 'dlg-foot' }, error,
      h('button', { type: 'button', class: 'btn', onclick: () => dlg.close() }, 'Cancelar'),
      h('button', { class: 'btn primary' }, 'Aplicar y reiniciar')));

  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const patch = { l1i: {}, l1d: {}, l2: {} };
    for (const el of form.querySelectorAll('[name]')) {
      const [head, tail] = el.name.split('.');
      const raw = el.type === 'checkbox' ? el.checked : el.value;
      const v = raw === 'true' ? true : raw === 'false' ? false : typeof raw === 'string' && /^\d+$/.test(raw) ? Number(raw) : raw;
      if (tail) patch[head][tail] = v; else patch[head] = v;
    }
    try {
      await apply(patch);
      dlg.close();
    } catch (err) {
      error.textContent = err.message;
    }
  });
  dlg.replaceChildren(form);
  dlg.showModal();
}
