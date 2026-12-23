# rv32-studio

Simulador educativo de **RISC-V RV32IM + Zicsr** con interfaz web, escrito en Rust. Ensambla, ejecuta ciclo a ciclo (hacia delante y hacia atrás) y muestra qué hace un pipeline clásico de cinco etapas, sus cachés y su memoria.

Es **un único ejecutable de unos 2,6 MB** que lleva dentro el servidor y la interfaz. No necesita Node, conexión a Internet ni ficheros aparte.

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
| `Esc` y luego `Tab` | Salir del editor con el teclado (`Tab` solo, sangra) |

## Ensamblador

**Instrucciones**: RV32I completo, extensión M y Zicsr (`cycle`, `time`, `instret`, sus mitades altas y `mscratch`).

**Pseudoinstrucciones**: `li la mv not neg nop seqz snez sltz sgtz sgt sgtu zext.b`, `beqz bnez blez bgez bltz bgtz bgt ble bgtu bleu`, `j jr ret call tail`, `csrr csrw csrs csrc csrwi csrsi csrci`, `rdcycle rdtime rdinstret` (y sus variantes `h`), y cargas y almacenamientos con etiqueta (`lw t0, var` · `sw t0, var, t1`).

**Directivas**

| Grupo | Directivas |
|---|---|
| Secciones | `.text .data .rodata .bss .section` |
| Datos | `.byte .half .word` (y alias), `.ascii .asciz .string`, `.space .zero .skip`, `.comm .lcomm` |
| Alineación | `.align .p2align` (potencia de 2), `.balign` (bytes) |
| Símbolos | `.globl .global`, `.equ .set .eqv` |

Admite expresiones, `%hi %lo %pcrel_hi %pcrel_lo`, etiquetas numéricas (`1:` con `1b`/`1f`) y repetición `.word 0 : 64`.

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

@@RESULTADOS@@

## Limitaciones

- No hay servicios de entrada (`ReadInt`, `ReadString`…): el programa no puede leer del teclado.
- El ensamblador no admite `.macro`, `.include` ni `.rept`; avisa con un error claro.
- Multiplicar y dividir ocupa un solo ciclo en EX.
- No se implementan las extensiones A, F, D ni C, `fence.i` ni los modos privilegiados.
- La salida de consola se conserva hasta 256 KiB.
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
