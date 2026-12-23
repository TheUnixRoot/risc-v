# STATE — rv32-studio

> Protocolo anti-amnesia: leer este fichero antes de tocar nada y continuar por el primer hito sin marcar.

## Hitos
- [x] H0 · Workspace y esqueleto
- [x] H1 · Núcleo RV32IM + Zicsr + monociclo
- [x] H2 · Ensamblador, desensamblador, ELF32, ejemplos
- [x] H3 · Cachés, pipeline, snapshots y test de oro
- [x] H4 · Servidor axum + API REST + CLI
- [x] H5 · Interfaz web
- [x] H6 · Docker, cruzado Windows y CI
- [x] H7 · Verificación integral, README, DONE.flag

### Ronda 2 · v2.0 «SoC Edition»
- [x] H8 · Bus MMIO y periféricos (`soc.rs`): CLINT, framebuffer 64×64, entrada, UART, GPIO, PRNG
- [x] H9 · Modo máquina: CSR, `mret`, `wfi`, excepciones e interrupciones precisas en los dos motores
- [x] H10 · Caché L2 unificada, AMAT y coherencia L1D→L2→RAM
- [x] H11 · Ráfagas (`/api/run-burst`), framebuffer compacto y endpoints `/api/soc/*`
- [x] H12 · Pestaña «SoC & Pantalla 64×64», L2 en la interfaz y ejemplos 07–10
- [x] H13 · Verificación integral v2, Docker, README y `DONE_V2.flag`

## Decisiones de diseño
- **Mapa de memoria** (ensamblador): text `0x00400000` (solo lectura), data `0x10000000`, heap a continuación, pila hasta `0x80000000`. Los ELF usan sus propios `PT_LOAD`.
- **Cachés con datos reales**: en write-back la RAM queda obsoleta hasta el desalojo/flush; la vista de memoria de la UI es la coherente.
- **Excepciones precisas**: ECALL, CSR y trampas se resuelven en WB, de modo que lo especulativo nunca tiene efectos.
- **Saltos resueltos en EX** (2 ciclos). 1-bit/2-bit: BHT consultada en ID (1 ciclo si se predice tomado). BTB: predicción en IF (0 ciclos).
- **Pila de CPI**: cada burbuja lleva su causa, así `ciclos = instret + Σ burbujas` es un invariante testeado.
- **Time travel**: puntos de control cada 64 ticks + re-ejecución determinista, en vez de 2000 copias completas.
- **Sesiones**: cabecera `X-Session-Id` (una por pestaña); sin cabecera se usa la sesión `default`, cómoda para `curl`.
- Las lecturas de `cycle` dependen de la microarquitectura: los ejemplos no dejan ciclos en registros ni consola por defecto.
- **Peticiones acotadas**: 100 000 ciclos y 2 s por petición, y un cerrojo asíncrono por sesión, de modo que una sesión ocupada no frena a las demás.
- **Entradas hostiles**: nombres de 255 caracteres como máximo, `.text` de 256 KiB, reubicaciones sin anidar y `.eqv` con expansión limitada; un fuente pequeño no puede agotar la memoria.
- **Otras webs**: los POST con `Sec-Fetch-Site` u `Origin` ajenos se rechazan (403).
- **RARS frente a GNU as**: donde discrepan manda RARS en lo que solo existe en RARS (`.eqv`, `.align` tras etiqueta, listas sin comas); la precedencia de expresiones es la de C, como Ripes.
- **Interfaz**: las acciones pasan por una cola (`action`/`exclusive` en `main.js`), y el fuente se guarda en `sessionStorage` para recuperar la sesión si el servidor se reinicia.

### Decisiones de la v2
- **MMIO**: ventanas en `0x0200_0000` (CLINT) y `0x4000_0000`–`0x4004_FFFF`; no tocan ninguna región de RAM de la v1. Si un ELF carga un segmento sobre una ventana, manda el ELF y ese periférico se desactiva.
- **MMIO nunca pasa por las cachés** y sus efectos ocurren en MEM. WB se evalúa antes que MEM en cada ciclo, así que una instrucción anulada por una excepción o interrupción anterior no llega a tocar el bus.
- **Tiempo del SoC**: `mtime = ciclos + desplazamiento`; la CSR `time` lee lo mismo.
- **Interrupciones** en la frontera de WB: la instrucción de WB se retira, `mepc` es la siguiente y se vacía lo más joven. Si MEM tiene un acceso a medias (fallo de caché), se espera a que termine.
- **`mtvec == 0`** significa «sin manejador»: las excepciones detienen el programa y `ecall` es el de RARS, como en la v1. `ebreak` siempre es del depurador.
- **Entradas externas e historial**: cada entrada (botón, UART, interruptor) crea un punto de control, porque la re-ejecución solo es determinista entre entradas.
- **`WFI`** retiene WB hasta que `mie & mip != 0`; con `mie = 0` no espera, porque nada podría despertarla. Los ciclos van a la causa `idle` de la pila de CPI y los vaciados por traps y `mret`, a `trap`.
- **Prueba de precisión** (`golden_interrupts_are_precise`): interrumpe el pipeline al azar, repite en monociclo las mismas interrupciones en la misma posición del programa y compara todo bit a bit.
- **L2**: con L2 activa, `hit_penalty_cycles` sustituye a la penalización de L1 y `ram_miss_penalty_cycles` se paga por cada línea movida entre L2 y RAM. No es inclusiva. Sin L1, cada acceso va directo a L2. El búfer de escritura ideal de la v1 se mantiene (write-through: 0 ciclos).
- **Pantalla por la API**: RGB de 24 bits en base64 (16 KiB). `version` es un hash del contenido; el cliente lo devuelve en `since` y recibe `dirty: false` sin píxeles si no ha cambiado. No hay estado por cliente en el servidor.
- **Modo rápido**: `run_burst(fast)` no guarda historial ni Gantt; el historial vuelve a empezar al final de la ráfaga.
- **Botones**: `/api/soc/input` sin `key` encola la tecla de cada botón recién pulsado (W, S, A, D, espacio, salto de línea).
- **Breakpoints en el pipeline**: se detiene al terminar ID, salvo que una instrucción de sistema o una interrupción habilitada pueda anular la instrucción; entonces se decide simulando un tick en una copia, justo antes de MEM. Así nunca se para después de un efecto MMIO ni dos veces por la misma ejecución.
- **Modo turbo de la interfaz**: cada fotograma del navegador simula el tiempo real transcurrido a un reloj elegible (8 MHz por defecto), con ráfagas que paran en `FB_COMMIT`. El reloj evita que un juego vaya demasiado rápido; Snake y la demo 09 marcan su ritmo con `mtimecmp`.
- **Teclado**: los mandos solo atienden al teclado con el foco dentro de la pestaña del SoC y fuera de sus cajas de texto. Tras usar un control con el ratón, el foco vuelve a la pantalla.
- **Mandos tras retroceder**: el paso atrás restaura los botones de aquel momento; al reanudar se reenvían los que están pulsados de verdad.
- **Identificadores de programa**: empiezan en la hora de arranque (ms × 1000), para que una página abierta antes de reiniciar el servidor detecte que su sesión ya no existe.
- **Ejemplos del SoC** (`Example.soc`): no terminan; los tests los comparan por fotogramas en vez de esperar a su final.
