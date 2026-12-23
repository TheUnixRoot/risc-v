# ============================================================
#  09 · Interrupciones de temporizador
# ============================================================
#  Pestaña «SoC & Pantalla 64×64» → «Modo Turbo Display».
#
#  Dos tareas a la vez en un solo procesador:
#   - El manejador de interrupción, cada PERIODO ciclos: mueve la
#     luz de los LEDs, cuenta en el display, anima las barras y
#     programa la siguiente interrupción.
#   - El programa principal, un bucle sin fin que mira los
#     interruptores SW0-SW7 y cambia el color del fondo.
#
#  El principal nunca llama al manejador: es el hardware quien lo
#  interrumpe entre dos instrucciones cualesquiera. Por eso el
#  manejador guarda en la pila todo registro que usa. Observa mepc,
#  mcause y «traps atendidos» en el monitor M-mode.
# ============================================================

        .eqv PANTALLA,   0x40000000
        .eqv FB_CONTROL, 0x40004000     # +0xC = FB_COMMIT
        .eqv GPIO,       0x40030000     # +0 LEDs, +4 interruptores, +8 display
        .eqv MTIMECMP,   0x02004000
        .eqv MTIME,      0x0200BFF8
        .eqv PERIODO,    400000            # ciclos entre interrupciones
        .eqv FILAS_FONDO, 32            # el fondo ocupa la mitad superior

        .data
ticks:  .word 0
luz:    .word 1                 # patrón de los LEDs
sentido: .word 0                # 0 = hacia la izquierda, 1 = derecha
tonos:  .word 0x00FF4040, 0x00FF8020, 0x00FFD020, 0x0080FF40
        .word 0x0020E0A0, 0x0020A0FF, 0x006060FF, 0x00C040FF

        .text
main:
        la   t0, manejador
        csrw mtvec, t0          # dónde saltar en cada trap

        li   t0, MTIME          # primera interrupción: ahora + PERIODO
        lw   t1, 0(t0)
        li   t2, PERIODO
        add  t1, t1, t2
        li   t0, MTIMECMP
        sw   t1, 0(t0)
        sw   zero, 4(t0)

        li   t0, 0x80
        csrw mie, t0            # mie.MTIE
        csrsi mstatus, 8        # mstatus.MIE: a partir de aquí, interrumpe

# ------------------------------------------------------------
# Programa principal: fondo según los interruptores.
#   SW0-SW2 = rojo, SW3-SW5 = verde, SW6-SW7 = azul
# ------------------------------------------------------------
        li   s0, GPIO
        li   s1, -1             # último valor pintado
principal:
        lw   s2, 4(s0)          # GPIO_SWITCHES
        beq  s2, s1, principal
        mv   s1, s2

        andi t0, s2, 7          # 0..7 → 0..252
        li   t3, 36
        mul  t0, t0, t3
        srli t1, s2, 3
        andi t1, t1, 7
        mul  t1, t1, t3
        srli t2, s2, 6
        li   t3, 85
        mul  t2, t2, t3
        slli t0, t0, 16
        slli t1, t1, 8
        or   t0, t0, t1
        or   t0, t0, t2
        li   t3, 0x00101828     # con todos apagados, casi negro
        or   t0, t0, t3

        li   t1, PANTALLA
        li   t2, PANTALLA + FILAS_FONDO*256
1:      sw   t0, 0(t1)
        addi t1, t1, 4
        bne  t1, t2, 1b
        j    principal

# ------------------------------------------------------------
# Manejador de interrupción
# ------------------------------------------------------------
manejador:
        addi sp, sp, -48
        sw   t0, 0(sp)
        sw   t1, 4(sp)
        sw   t2, 8(sp)
        sw   t3, 12(sp)
        sw   t4, 16(sp)
        sw   t5, 20(sp)
        sw   t6, 24(sp)
        sw   a0, 28(sp)
        sw   a1, 32(sp)
        sw   a2, 36(sp)

        # Siguiente interrupción: mtimecmp += PERIODO. Sumar al valor
        # anterior, y no a mtime, evita acumular retrasos.
        li   t0, MTIMECMP
        lw   t1, 0(t0)
        li   t2, PERIODO
        add  t2, t1, t2
        sltu t3, t2, t1         # acarreo
        lw   t4, 4(t0)
        add  t4, t4, t3
        li   t3, -1
        sw   t3, 0(t0)
        sw   t4, 4(t0)
        sw   t2, 0(t0)

        la   t0, ticks
        lw   a0, 0(t0)
        addi a0, a0, 1
        sw   a0, 0(t0)
        li   a1, GPIO
        sw   a0, 8(a1)          # display de 7 segmentos

        # La luz va y viene entre LED0 y LED15.
        la   t0, luz
        lw   t1, 0(t0)
        lw   t2, 4(t0)          # sentido
        beqz t2, 1f
        srli t1, t1, 1
        li   t3, 1
        bne  t1, t3, 2f
        sw   zero, 4(t0)
        j    2f
1:      slli t1, t1, 1
        li   t3, 0x8000
        bne  t1, t3, 2f
        li   t3, 1
        sw   t3, 4(t0)
2:      sw   t1, 0(t0)
        sw   t1, 0(a1)          # GPIO_LEDS

        # 16 barras de 4 píxeles en la mitad inferior. La altura de
        # cada una es una onda triangular desfasada.
        li   a2, 0              # barra
barra:
        slli t0, a2, 2
        add  t0, t0, a0
        andi t0, t0, 63
        li   t1, 32
        blt  t0, t1, 3f
        li   t1, 63
        sub  t0, t1, t0
3:      li   t1, 32             # filas apagadas por encima
        sub  t0, t1, t0
        srli t2, a2, 1
        slli t2, t2, 2
        la   t3, tonos
        add  t2, t2, t3
        lw   t2, 0(t2)          # color de la barra
        li   t3, PANTALLA + FILAS_FONDO*256
        slli t4, a2, 4
        add  t3, t3, t4         # esquina superior de la barra
        li   t4, 0              # fila
4:      mv   t5, zero
        blt  t4, t0, 5f
        mv   t5, t2
5:      sw   t5, 0(t3)
        sw   t5, 4(t3)
        sw   t5, 8(t3)
        sw   zero, 12(t3)       # separación
        addi t3, t3, 256
        addi t4, t4, 1
        li   t6, 32
        bne  t4, t6, 4b
        addi a2, a2, 1
        li   t6, 16
        bne  a2, t6, barra

        li   t0, FB_CONTROL
        sw   zero, 12(t0)       # FB_COMMIT

        lw   t0, 0(sp)
        lw   t1, 4(sp)
        lw   t2, 8(sp)
        lw   t3, 12(sp)
        lw   t4, 16(sp)
        lw   t5, 20(sp)
        lw   t6, 24(sp)
        lw   a0, 28(sp)
        lw   a1, 32(sp)
        lw   a2, 36(sp)
        addi sp, sp, 48
        mret                    # vuelve a la instrucción interrumpida
