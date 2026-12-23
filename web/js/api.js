// Cliente de la API REST. Cada pestaña del navegador tiene su propia sesión en el servidor.
import { store } from './util.js';

let session = null;

// crypto.randomUUID solo existe en contextos seguros; getRandomValues, siempre.
const newId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');

/**
 * Elige la sesión de esta pestaña. Al duplicar una pestaña el navegador copia también su
 * sessionStorage: si otra ya usa la sesión guardada, esta empieza una nueva.
 */
export async function openSession() {
  let id = store.get('rv32.session');
  const channel = 'BroadcastChannel' in window ? new BroadcastChannel('rv32-studio') : null;
  if (id && channel) {
    const taken = await new Promise((resolve) => {
      channel.onmessage = (e) => e.data.inUse === id && resolve(true);
      channel.postMessage({ ask: id });
      setTimeout(() => resolve(false), 120);
    });
    if (taken) id = null;
  }
  id ??= newId();
  store.set('rv32.session', id);
  session = id;
  if (channel) channel.onmessage = (e) => e.data.ask === id && channel.postMessage({ inUse: id });
}

export class ApiError extends Error {
  constructor(message, diagnostics = []) {
    super(message);
    this.diagnostics = diagnostics;
  }
}

async function call(method, path, body, headers = {}) {
  let res;
  try {
    res = await fetch('/api' + path, { method, body, headers: { 'X-Session-Id': session, ...headers } });
  } catch {
    throw new ApiError('No hay conexión con el servidor. ¿Sigue en marcha rv32-studio?');
  }
  let data;
  try {
    data = await res.json();
  } catch {
    throw new ApiError(`Respuesta inesperada del servidor (${res.status})`);
  }
  if (!res.ok) throw new ApiError(data.error || `Error ${res.status}`, data.diagnostics);
  return data;
}

const get = (path) => call('GET', path);
const post = (path, data = {}) => call('POST', path, JSON.stringify(data), { 'Content-Type': 'application/json' });

export const api = {
  examples: () => get('/examples'),
  program: () => get('/program'),
  state: () => get('/state'),
  memory: (addr, len) => get(`/memory?addr=${addr >>> 0}&len=${len}`),
  loadAsm: (source, name, config) => post('/load/asm', config ? { source, name, config } : { source, name }),
  loadElf: (file) => {
    const form = new FormData();
    form.append('file', file, file.name);
    return call('POST', '/load/elf', form);
  },
  config: (patch) => post('/config', patch),
  step: (cycles = 1) => post('/step', { cycles }),
  stepBack: (cycles = 1) => post('/step-back', { cycles }),
  run: (max) => post('/run', { max_cycles: max }),
  reset: () => post('/reset'),
  breakpoints: (pcs) => post('/breakpoints', { pcs }),
  burst: (max, since) => post('/run-burst', { max_cycles: max, fast_mode: true, stop_on_frame_commit: true, since }),
  screen: (since) => get(`/soc/framebuffer${since ? `?since=${since}` : ''}`),
  buttons: (state) => post('/soc/input', { state }),
  switches: (state) => post('/soc/switches', { state }),
  uart: (text) => post('/soc/uart/send', { text }),
};
