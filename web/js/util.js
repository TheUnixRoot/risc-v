// Utilidades de DOM y formato.

export const ABI = ['zero', 'ra', 'sp', 'gp', 'tp', 't0', 't1', 't2', 's0', 's1', 'a0', 'a1', 'a2', 'a3', 'a4', 'a5',
  'a6', 'a7', 's2', 's3', 's4', 's5', 's6', 's7', 's8', 's9', 's10', 's11', 't3', 't4', 't5', 't6'];

export const $ = (id) => document.getElementById(id);

/** Crea un elemento. Todo el texto pasa por nodos de texto: nunca se interpreta como HTML. */
export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  apply(el, props);
  el.append(...children.flat().filter((c) => c != null && c !== false));
  return el;
}

const SVG = 'http://www.w3.org/2000/svg';
export function s(tag, props = {}, ...children) {
  const el = document.createElementNS(SVG, tag);
  apply(el, props);
  el.append(...children.flat().filter((c) => c != null && c !== false));
  return el;
}

function apply(el, props) {
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'style') Object.assign(el.style, v);
    else if (k === 'value') el.value = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
}

export const hex = (n, digits = 8) => '0x' + (n >>> 0).toString(16).padStart(digits, '0');
/** Hexadecimal sin ceros a la izquierda, para los rótulos del diagrama. */
export const shortHex = (n) => '0x' + (n >>> 0).toString(16);
export const num = (n) => n.toLocaleString('es-ES');
export const pct = (x) => (x == null ? '–' : (x * 100).toLocaleString('es-ES', { maximumFractionDigits: 1 }) + ' %');
export const reg = (r) => (r == null ? '–' : ABI[r]);

export function toast(message, kind = 'info') {
  // Un aviso informativo sustituye al anterior; los errores se acumulan.
  if (kind === 'info') $('toasts').querySelector('.info')?.remove();
  const el = h('div', { class: `toast ${kind}` }, message);
  $('toasts').append(el);
  setTimeout(() => el.remove(), kind === 'error' ? 7000 : 3500);
}

/** Almacenamiento que tolera navegadores que lo bloquean. */
export const store = {
  get(key) { try { return sessionStorage.getItem(key); } catch { return null; } },
  set(key, value) { try { sessionStorage.setItem(key, value); } catch { /* sin persistencia */ } },
};
