# rv32-studio

Simulador educativo de **RISC-V RV32IM + Zicsr** con interfaz web, escrito en Rust. Ensambla, ejecuta ciclo a ciclo (hacia delante y hacia atrás) y muestra qué hace un pipeline clásico de cinco etapas, sus cachés y su memoria. Alrededor del procesador hay un pequeño SoC: pantalla de 64×64, mandos, UART, LEDs, temporizador e interrupciones.

Es **un único ejecutable de unos 3 MB** que lleva dentro el servidor y la interfaz. No necesita Node, conexión a Internet ni ficheros aparte.

![Snake en la pestaña del SoC](docs/soc.png)

![Pestaña del pipeline](docs/pipeline.png)

## Ponerlo en marcha

Al arrancar, abre **http://localhost:8080** y pulsa `F10` para avanzar un ciclo.

| Dónde | Cómo |
|---|---|
| **Docker** | `docker compose up --build` |
| **Docker, sin compose** | `docker build -t rv32-studio . && docker run --rm -p 8080:8080 rv32-studio` |
| **Linux** | `cargo build --release && ./target/release/rv32-studio serve --open` |
| **Windows** | Doble clic en `rv32-studio.exe`: arranca y abre el navegador. Para compilarlo: `cargo build --release` |

- Compilar requiere Rust 1.85 o posterior.
- `scripts/build_targets.sh` deja en `dist/` el binario de Linux y, si está mingw-w64, el `.exe` de Windows.
- El workflow `.github/workflows/release.yml` compila y prueba en Linux y Windows. Al subir una etiqueta `v*` publica los dos ejecutables como release.
- `serve` escucha por defecto en todas las interfaces (`0.0.0.0`). Para limitarlo a tu equipo: `serve --host 127.0.0.1`.

## Qué incluye

- **Editor** con resaltado y errores en su línea y columna, y desensamblado con breakpoints y la etapa de cada instrucción.
- **Pipeline**: camino de datos animado, registros intermedios, forwarding EX→EX y MEM→EX, stalls y flushes.
- **Diagrama Gantt** de instrucciones por ciclo.
- **Cachés L1I, L1D y L2 unificada** configurables (conjuntos, vías, línea, LRU/FIFO/aleatorio, write-back/write-through, penalización), con el desglose Tag | Index | Offset de cada acceso y el tiempo medio de acceso (AMAT).
- **SoC**: pantalla de 64×64, mandos, UART, LEDs, interruptores, display de 7 segmentos, generador aleatorio y temporizador CLINT.
- **Modo máquina**: interrupciones y excepciones precisas con `mtvec`, `mret` y `wfi`.
- **Memoria** en hexadecimal y ASCII, con lo recién escrito resaltado.
- **Métricas**: CPI, IPC, stalls, flushes, acierto de saltos y de cachés, y en qué se va cada ciclo.
- **Paso atrás** de hasta 2000 pasos.
- **Carga de ELF32** RISC-V enlazados estáticamente.
- **Diez ejemplos** comentados, entre ellos el Juego de la vida y un Snake jugable. Al elegir uno en la web se aplica el hardware con el que mejor se entiende.

### Atajos

| Tecla | Acción |
|---|---|
| `Ctrl+Enter` | Ensamblar |
| `F10` / `Shift+F10` | Avanzar / retroceder un ciclo |
| `F5` | Ejecutar o pausar |
| `Tab` / `Shift+Tab` | Sangrar / quitar sangría en el editor |
| `Esc` y luego `Tab` | Salir del editor con el teclado |

## La pantalla y los mandos

1. Elige un ejemplo del 07 al 10: se abre la pestaña **SoC & Pantalla 64×64**.
2. Pulsa **Modo Turbo Display**. Se ejecuta sin parar y se muestra cada fotograma que el programa confirma.

| Ejemplo | Qué hacer |
|---|---|
| `07_game_of_life_64x64` | Mirar: verde nace, azul sobrevive, rojo muere. Espacio siembra más ruido. |
| `08_snake_64x64` | Mover con WASD, flechas o la cruceta. Enter o Espacio, otra partida tras el Game Over. |
| `09_timer_irq_soc` | Mover SW0–SW7 para cambiar el fondo mientras las interrupciones animan las barras. |
| `10_uart_console_soc` | Escribir en la terminal UART: `1`, `0`, `p`, `c` u otra tecla. |

- **Teclado**: funciona con el foco en la pestaña del SoC (basta con pulsar sobre la pantalla). En el editor las teclas escriben, como siempre.
- **Reloj**: ciclos simulados por segundo. Con 8 MHz, el valor inicial, Snake va a buen ritmo; «Sin límite» exprime la máquina.
- **Inspector**: al pasar el ratón por la pantalla muestra coordenadas, color y dirección del píxel.
- El turbo no guarda historial: al detenerlo, el paso atrás empieza a contar desde ahí.

## Ensamblador

**Instrucciones**: RV32I completo, extensión M, `mret`, `wfi` y Zicsr (`cycle`, `time`, `instret`, sus mitades altas y las CSR de modo máquina).

**Pseudoinstrucciones**: `li la mv not neg nop seqz snez sltz sgtz sgt sgtu zext.b zext.h sext.b sext.h`, `beqz bnez blez bgez bltz bgtz bgt ble bgtu bleu`, `j b jr ret call tail`, `csrr csrw csrs csrc csrwi csrsi csrci`, `rdcycle rdtime rdinstret` (y sus variantes `h`), y cargas y almacenamientos con etiqueta (`lw t0, var` · `sw t0, var, t1`).

**Directivas**

| Grupo | Directivas |
|---|---|
| Secciones | `.text .data .rodata .bss .section` |
| Datos | `.byte .half .word` (y alias), `.ascii .asciz .string`, `.space .zero .skip`, `.comm .lcomm` |
| Alineación | `.align .p2align` (potencia de 2), `.balign` (bytes) |
| Símbolos | `.globl .global`, `.equ .set .eqv` |

Admite expresiones, `%hi %lo %pcrel_hi %pcrel_lo`, etiquetas numéricas (`1:` con `1b`/`1f`) y repetición `.word 0 : 64`. La precedencia es la de C.

**Compatibilidad con RARS**

- `.eqv` sustituye texto: vale para números, registros, `4(sp)` o cadenas, con coma o sin ella.
- Las listas de datos admiten espacios en lugar de comas y pueden seguir en la línea siguiente.
- `.data` y `.text` admiten una dirección, siempre que esté dentro de su sección y no retroceda.
- Una etiqueta justo antes de `.align`, en los datos, apunta al dato ya alineado. Con `.balign` y `.p2align` se sigue a GNU as.
- Los inmediatos negativos pueden escribirse en 32 bits: `xori t0, t0, 0xFFFFFFFF`.

### Llamadas al sistema

El servicio va en `a7`, como en RARS.

| `a7` | Servicio | Argumentos |
|---:|---|---|
| 1 | Imprimir entero con signo | `a0` |
| 4 | Imprimir cadena terminada en 0 | `a0` = dirección |
| 9 | Reservar heap (`sbrk`) | `a0` = bytes; devuelve la dirección en `a0` |
| 10 | Terminar con código 0 | |
| 11 | Imprimir carácter | `a0` |
| 17, 93 | Terminar con código | `a0` |
| 34, 35, 36 | Imprimir en hexadecimal, binario o sin signo | `a0` |
| 64 | `write` | `a0` = descriptor 1 o 2, `a1` = dirección, `a2` = longitud |

### Mapa de memoria

| Zona | Dirección |
|---|---|
| Código (solo lectura) | `0x00400000` |
| Datos | `0x10000000` (`gp` = `0x10008000`) |
| Heap | `0x10400000` |
| Pila | crece hacia abajo desde `sp` = `0x7ffffff0` |

Un ELF conserva las direcciones con las que se enlazó. Si alguno de sus segmentos cae sobre un periférico, ese periférico queda desactivado.

### Periféricos (MMIO)

Los registros son de 32 bits. Ningún acceso a ellos pasa por las cachés.

| Dirección | Registro | Acceso | Función |
|---|---|:-:|---|
| `0x0200BFF8`, `0x0200BFFC` | `MTIME` | L/E | Ciclos, 64 bits (baja y alta) |
| `0x02004000`, `0x02004004` | `MTIMECMP` | L/E | Interrumpe cuando `mtime ≥ mtimecmp` |
| `0x40000000`–`0x40003FFF` | Píxeles | L/E | `0x00RRGGBB` en `0x40000000 + (y·64 + x)·4` |
| `0x40004000`, `0x40004004` | `FB_WIDTH`, `FB_HEIGHT` | L | 64 y 64 |
| `0x40004008` | `FB_CLEAR` | E | Rellena la pantalla con el color escrito |
| `0x4000400C` | `FB_COMMIT` | E | Muestra lo dibujado como un fotograma |
| `0x40004010` | `FB_FRAME_COUNT` | L | Fotogramas confirmados |
| `0x40010000` | `INPUT_STATE` | L | Botones pulsados: bit 0 arriba, 1 abajo, 2 izquierda, 3 derecha, 4 A, 5 Start |
| `0x40010004` | `INPUT_LAST_KEY` | L | Siguiente tecla en ASCII, o 0. Leerla la saca de la cola |
| `0x40020000` | `UART_TX` | E | Envía un byte |
| `0x40020004` | `UART_RX` | L | Recibe un byte y lo saca de la cola |
| `0x40020008` | `UART_STATUS` | L | Bit 0: se puede enviar. Bit 1: hay algo que leer |
| `0x40030000` | `GPIO_LEDS` | L/E | 16 LEDs |
| `0x40030004` | `GPIO_SWITCHES` | L | 8 interruptores |
| `0x40030008` | `GPIO_SEVEN_SEG` | L/E | Número en decimal, o en hexadecimal si el bit 31 es 1 |
| `0x40040000` | `RNG_VALUE` | L | Número pseudoaleatorio de 32 bits (xorshift32) |
| `0x40040004` | `RNG_SEED` | E | Semilla; 0 restaura la inicial |

Un programa que nunca escribe en `FB_COMMIT` ve sus píxeles al momento. En cuanto lo usa, la pantalla solo cambia con cada confirmación.

### Interrupciones y excepciones

- **CSR**: `mstatus` (bits `MIE` y `MPIE`), `mie`, `mip`, `mtvec`, `mepc`, `mcause`, `mtval` y `mscratch`. Todo se ejecuta en modo máquina.
- **Fuentes**: temporizador (`mcause` = `0x80000007`) y externa (`0x8000000B`), pendiente mientras haya teclas o bytes de UART sin leer.
- **Precisas**: `mepc` separa siempre lo ejecutado de lo que no, también en el pipeline. Entrar en el manejador o salir con `mret` vacía las etapas más jóvenes.
- **`wfi`** duerme hasta que haya una interrupción pendiente y habilitada en `mie`, aunque `mstatus.MIE` sea 0.
- **Sin manejador** (`mtvec` = 0), una excepción detiene el programa y `ecall` usa los servicios de RARS. Con manejador, ambas saltan a él. `ebreak` siempre pausa el simulador.

```asm
        la    t0, manejador
        csrw  mtvec, t0
        li    t0, 0x02004000      # mtimecmp = 10000
        li    t1, 10000
        sw    t1, 0(t0)
        sw    zero, 4(t0)
        li    t0, 0x80
        csrw  mie, t0             # habilita la del temporizador
        csrsi mstatus, 8          # y las interrupciones en general
```

## Modelo de tiempo

- Los saltos se resuelven en EX: un fallo de predicción cuesta 2 ciclos.
- Los predictores de 1 y 2 bits actúan en ID, así que un salto tomado y bien predicho cuesta 1 ciclo. El BTB actúa en IF y no cuesta ninguno.
- Con forwarding solo para el *load-use* (1 ciclo). Sin él, una dependencia inmediata para 2 ciclos.
- El banco de registros escribe en la primera mitad del ciclo y lee en la segunda.
- Un fallo de L1D congela el pipeline de IF a MEM. Uno de L1I solo retiene la búsqueda.
- Excepciones, interrupciones, `ecall` y CSR surten efecto en WB: lo especulativo nunca deja rastro, tampoco en los periféricos.
- Con L2, un fallo de L1 cuesta la consulta a L2 (4 ciclos) y, si tampoco está allí, 30 más por la línea de RAM. La penalización propia de cada L1 deja de usarse. Sin L1, todos los accesos van a L2.
- Todos los ciclos tienen causa: `ciclos = instrucciones + burbujas`, y los tests lo comprueban.

En modo pipeline, un breakpoint se detiene cuando su instrucción termina ID, antes de ejecutarse. Si algo anterior aún puede anularla (una CSR, `ecall`, `wfi` o una interrupción habilitada), espera hasta justo antes de MEM. `ebreak` pausa al llegar a WB, así que las instrucciones siguientes ya van avanzadas.

## Línea de comandos

```console
$ rv32-studio run example:01_fibonacci
$ rv32-studio run programa.s --forwarding off --predictor btb --cache-l1d sets=16,ways=2,line=16 --cache-l2 on
$ rv32-studio run programa.elf --mode single --json
$ rv32-studio examples 05_quicksort_recursive > quicksort.s
```

El código de salida es el del programa simulado. Además: 2 si hay error de uso o de ensamblado, 3 si el programa provoca una excepción y 4 si agota `--max-cycles`. `run` usa el hardware por defecto (pipeline, forwarding, sin cachés) salvo que se indique otra cosa.

## Resultados medidos

Medido con el propio binario (`rv32-studio run`). Los ciclos son deterministas: salen iguales en cualquier máquina.

**Forwarding** · `02_hazards_forwarding` (766 instrucciones)

| `--forwarding` | Ciclos | CPI | Stalls de datos |
|---|---:|---:|---:|
| `on` | 918 | 1,198 | 50 |
| `off` | 1973 | 2,576 | 1105 |

**Caché L1D** · `04_cache_row_vs_col`, matriz de 32×32 con `--cache-l1d on` (512 bytes, 2 vías, líneas de 16 bytes)

| Recorrido | Aciertos L1D | Ciclos | CPI |
|---|---:|---:|---:|
| Por filas | 75,0 % | 9761 | 1,897 |
| Por columnas | 0,0 % | 17 599 | 3,319 |
| Ambos seguidos | 37,5 % | 27 347 | 2,619 |

La constante `RECORRIDO` del ejemplo elige cuál se ejecuta.

**Caché L2** · el mismo ejemplo con `--cache-l1i penalty=34 --cache-l1d penalty=34`, para que ir a RAM cueste lo mismo (34 ciclos) con y sin `--cache-l2 on` (8 KiB, 4 vías, líneas de 32 bytes)

| Recorrido | Ciclos sin L2 | Ciclos con L2 | AMAT de datos sin L2 | AMAT de datos con L2 |
|---|---:|---:|---:|---:|
| Por filas | 16 145 | 12 245 | 9,50 | 5,78 |
| Por columnas | 42 481 | 15 511 | 35,00 | 8,88 |
| Ambos seguidos | 58 409 | 23 729 | 22,25 | 5,46 |

El recorrido por columnas sigue fallando siempre en L1D, pero la matriz cabe en L2.

**Predicción de saltos** · `03_branch_prediction` (567 instrucciones)

| `--predictor` | Precisión | Ciclos | CPI |
|---|---:|---:|---:|
| `not-taken` | 17,7 % | 887 | 1,564 |
| `1bit` | 65,1 % | 829 | 1,462 |
| `2bit` | 81,2 % | 767 | 1,353 |
| `btb` (2 bits) | 81,2 % | 643 | 1,134 |

**Los seis ejemplos que terminan** con el hardware por defecto

| Ejemplo | Instrucciones | Ciclos | CPI |
|---|---:|---:|---:|
| `01_fibonacci` | 268 | 312 | 1,164 |
| `02_hazards_forwarding` | 766 | 918 | 1,198 |
| `03_branch_prediction` | 567 | 887 | 1,564 |
| `04_cache_row_vs_col` | 10 443 | 14 547 | 1,393 |
| `05_quicksort_recursive` | 919 | 1330 | 1,447 |
| `06_ternary_gemv` | 1771 | 2217 | 1,252 |

Cada uno se simula en unos 10 ms o menos.

**Modo Turbo** · `07_game_of_life_64x64` en Chromium sin GPU, en una máquina virtual con 4 núcleos Xeon a 2,1 GHz. Estas cifras sí dependen de la máquina.

| Modo | Reloj | FPS | Ciclos por generación | Velocidad en la interfaz |
|---|---|---:|---:|---:|
| Pipeline (BTB) | 8 MHz | 52 | 104 298 | 5,5 MHz |
| Pipeline (BTB) | Sin límite | 46 | 104 298 | 4,8 MHz |
| Monociclo | 8 MHz o sin límite | 60 | 104 164 | 6,2 MHz |

A 60 FPS el límite lo pone el navegador: se muestra una generación por fotograma. El motor solo, sin interfaz ni historial, llega a unos 8 millones de ciclos por segundo en pipeline y a 24 en monociclo.

### Comprobaciones

- **243 tests**, todos en verde: 212 del núcleo y 31 del servidor y la línea de comandos. `cargo clippy -- -D warnings` no da avisos.
- Los tests de oro ejecutan programas aleatorios en modo monociclo y en pipeline con distintas configuraciones, y exigen el mismo estado final. Otros interrumpen el pipeline al azar y comprueban que las interrupciones son precisas.
- Los ejemplos del SoC se comparan con modelos aparte: el Juego de la vida, píxel a píxel durante 300 generaciones; Snake, fotograma a fotograma en partidas al azar y hasta llenar el tablero.
- Durante el desarrollo se comparó además con herramientas externas, que no forman parte de `cargo test`:
  - con `qemu-riscv32`, programas aleatorios y código C compilado con clang;
  - con `llvm-mc`, la codificación de más de 1600 líneas;
  - con RARS, los 29 tests de enteros de su batería, que pasan todos.

## Limitaciones

- No hay servicios de entrada de RARS (`ReadInt`, `ReadString`…). Para leer del teclado están `INPUT_*` y la UART.
- El ensamblador no admite `.macro`, `.include` ni `.rept`; avisa con un error claro.
- Multiplicar y dividir ocupa un solo ciclo en EX.
- No se implementan las extensiones A, F, D ni C, `fence.i` ni los modos supervisor y usuario. `mtvec` solo admite el modo directo.
- No hay sonido ni DMA, y los periféricos responden sin ciclos de espera.
- La salida de consola se conserva hasta 256 KiB.
- Tamaños máximos: 1 MiB de código fuente, 256 KiB de `.text`, 4 MiB de datos y 8 MiB por ELF.
- La API simula como mucho 100 000 ciclos o 2 segundos por petición; la interfaz encadena las que hagan falta.
- No hay autenticación: está pensado para uso local o en un aula, no para exponerlo a Internet.

## Desarrollo

```text
crates/rv32-core     Simulador puro, sin E/S: ISA, ensamblador, ELF, pipeline, cachés, SoC, paso atrás
crates/rv32-server   API REST (axum), sesiones, CLI y ficheros web incrustados
web/                 Interfaz: HTML, CSS y módulos ES sin dependencias
```

```console
$ cargo test --workspace
$ cargo clippy --workspace --all-targets -- -D warnings
```

`STATE.md` recoge el estado del proyecto y las decisiones de diseño. La API usa la cabecera `X-Session-Id` para separar sesiones; sin ella, todas las peticiones comparten la sesión `default`:

```console
$ curl -s localhost:8080/api/load/asm -H 'Content-Type: application/json' -d '{"source":"li a0, 42\nli a7, 1\necall"}'
$ curl -s localhost:8080/api/run -H 'Content-Type: application/json' -d '{"max_cycles":1000}'
```

Rutas del SoC: `POST /api/run-burst` (`max_cycles`, `fast_mode`, `stop_on_frame_commit`), `GET /api/soc/framebuffer` (RGB en base64), `POST /api/soc/input` (`state`, `key`), `POST /api/soc/uart/send` (`data`) y `POST /api/soc/switches` (`state`).

```console
$ curl -s localhost:8080/api/run-burst -H 'Content-Type: application/json' -d '{"max_cycles":100000,"fast_mode":true,"stop_on_frame_commit":true}'
$ curl -s localhost:8080/api/soc/framebuffer
```
