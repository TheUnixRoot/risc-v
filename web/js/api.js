// Cliente de la API REST. Cada pestaña del navegador tiene su propia sesión en el servidor.
import { store } from './util.js';

function sessionId() {
  let id = store.get('rv32.session');
  if (!id) {
    // crypto.randomUUID solo existe en contextos seguros; getRandomValues, siempre.
    id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');
    store.set('rv32.session', id);
  }
  return id;
}
const SESSION = sessionId();

export class ApiError extends Error {
  constructor(message, diagnostics = []) {
    super(message);
    this.diagnostics = diagnostics;
  }
}

async function call(method, path, body, headers = {}) {
  let res;
  try {
    res = await fetch('/api' + path, { method, body, headers: { 'X-Session-Id': SESSION, ...headers } });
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
};
