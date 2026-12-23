# rv32-studio

Simulador educativo de **RISC-V RV32IM + Zicsr** con interfaz web, escrito en Rust. Ensambla, ejecuta ciclo a ciclo (hacia delante y hacia atrás) y muestra qué hace un pipeline clásico de cinco etapas, sus cachés y su memoria.

Es **un único ejecutable de unos 2,7 MB** que lleva dentro el servidor y la interfaz. No necesita Node, conexión a Internet ni ficheros aparte.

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
- **Cachés L1I y L1D** configurables (conjuntos, vías, línea, LRU/FIFO/aleatorio, write-back/write-through, penalización), con el desglose Tag | Index | Offset de cada acceso.
- **Memoria** en hexadecimal y ASCII, con lo recién escrito resaltado.
- **Métricas**: CPI, IPC, stalls, flushes, acierto de saltos y de cachés, y en qué se va cada ciclo.
- **Paso atrás** de hasta 2000 pasos.
- **Carga de ELF32** RISC-V enlazados estáticamente.
- **Seis ejemplos** comentados. Al elegir uno en la web se aplica el hardware con el que mejor se entiende.

### Atajos

| Tecla | Acción |
|---|---|
| `Ctrl+Enter` | Ensamblar |
| `F10` / `Shift+F10` | Avanzar / retroceder un ciclo |
| `F5` | Ejecutar o pausar |
| `Tab` / `Shift+Tab` | Sangrar / quitar sangría en el editor |
| `Esc` y luego `Tab` | Salir del editor con el teclado |

## Ensamblador

**Instrucciones**: RV32I completo, extensión M y Zicsr (`cycle`, `time`, `instret`, sus mitades altas y `mscratch`).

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

Un ELF conserva las direcciones con las que se enlazó.

## Modelo de tiempo

- Los saltos se resuelven en EX: un fallo de predicción cuesta 2 ciclos.
- Los predictores de 1 y 2 bits actúan en ID, así que un salto tomado y bien predicho cuesta 1 ciclo. El BTB actúa en IF y no cuesta ninguno.
- Con forwarding solo para el *load-use* (1 ciclo). Sin él, una dependencia inmediata para 2 ciclos.
- El banco de registros escribe en la primera mitad del ciclo y lee en la segunda.
- Un fallo de L1D congela el pipeline de IF a MEM. Uno de L1I solo retiene la búsqueda.
- Excepciones, `ecall` y CSR surten efecto en WB: lo especulativo nunca deja rastro.
- Todos los ciclos tienen causa: `ciclos = instrucciones + burbujas`, y los tests lo comprueban.

En modo pipeline, un breakpoint se detiene cuando su instrucción termina ID, antes de ejecutarse.

## Línea de comandos

```console
$ rv32-studio run example:01_fibonacci
$ rv32-studio run programa.s --forwarding off --predictor btb --cache-l1d sets=16,ways=2,line=16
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

**Predicción de saltos** · `03_branch_prediction` (567 instrucciones)

| `--predictor` | Precisión | Ciclos | CPI |
|---|---:|---:|---:|
| `not-taken` | 17,7 % | 887 | 1,564 |
| `1bit` | 65,1 % | 829 | 1,462 |
| `2bit` | 81,2 % | 767 | 1,353 |
| `btb` (2 bits) | 81,2 % | 643 | 1,134 |

**Los seis ejemplos** con el hardware por defecto

| Ejemplo | Instrucciones | Ciclos | CPI |
|---|---:|---:|---:|
| `01_fibonacci` | 268 | 312 | 1,164 |
| `02_hazards_forwarding` | 766 | 918 | 1,198 |
| `03_branch_prediction` | 567 | 887 | 1,564 |
| `04_cache_row_vs_col` | 10 443 | 14 547 | 1,393 |
| `05_quicksort_recursive` | 919 | 1330 | 1,447 |
| `06_ternary_gemv` | 1771 | 2217 | 1,252 |

Cada uno se simula en unos 10 ms o menos.

### Comprobaciones

- **173 tests**, todos en verde: 152 del núcleo y 21 del servidor y la línea de comandos. `cargo clippy -- -D warnings` no da avisos.
- Los tests de oro ejecutan programas aleatorios en modo monociclo y en pipeline con distintas configuraciones, y exigen el mismo estado final.
- Durante el desarrollo se comparó además con herramientas externas, que no forman parte de `cargo test`:
  - con `qemu-riscv32`, programas aleatorios y código C compilado con clang;
  - con `llvm-mc`, la codificación de más de 1600 líneas;
  - con RARS, los 29 tests de enteros de su batería, que pasan todos.

## Limitaciones

- No hay servicios de entrada (`ReadInt`, `ReadString`…): el programa no puede leer del teclado.
- El ensamblador no admite `.macro`, `.include` ni `.rept`; avisa con un error claro.
- Multiplicar y dividir ocupa un solo ciclo en EX.
- No se implementan las extensiones A, F, D ni C, `fence.i` ni los modos privilegiados.
- La salida de consola se conserva hasta 256 KiB.
- Tamaños máximos: 1 MiB de código fuente, 256 KiB de `.text`, 4 MiB de datos y 8 MiB por ELF.
- La API simula como mucho 100 000 ciclos o 2 segundos por petición; la interfaz encadena las que hagan falta.
- No hay autenticación: está pensado para uso local o en un aula, no para exponerlo a Internet.

## Desarrollo

```text
crates/rv32-core     Simulador puro, sin E/S: ISA, ensamblador, ELF, pipeline, cachés, paso atrás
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
