# ============================================================
#  07 · Juego de la vida de Conway en la pantalla de 64×64
# ============================================================
#  Pestaña «SoC & Pantalla 64×64» → «Modo Turbo Display».
#
#  Cada celda es un píxel y el mundo es un toro: lo que sale por
#  un borde entra por el contrario. Colores:
#     verde claro = acaba de nacer    azul  = sobrevive
#     rojo oscuro = acaba de morir    negro = vacía
#  El display de 7 segmentos cuenta generaciones.
#  ESPACIO o «A» siembra más ruido con el generador hardware.
#
#  Dos tableros en RAM (el actual y el siguiente) se intercambian
#  en cada generación. Cada uno mide 66×66 bytes: alrededor de las
#  64×64 celdas hay un marco con la copia del borde opuesto, y así
#  el bucle interior no necesita comprobar límites.
# ============================================================

        .eqv PANTALLA,   0x40000000
        .eqv FB_CONTROL, 0x40004000     # +0xC = FB_COMMIT
        .eqv ENTRADA,    0x40010000     # +4 = INPUT_LAST_KEY
        .eqv GPIO,       0x40030000     # +8 = 7 segmentos
        .eqv RNG,        0x40040000
        .eqv ANCHO,      66             # bytes por fila, con marco

        .data
# Color según estado anterior (bit 1) y nuevo (bit 0).
colores:
        .word 0x00000000        # 00: vacía
        .word 0x0080FF60        # 01: nace
        .word 0x00601010        # 10: muere
        .word 0x002080FF        # 11: sobrevive

# Patrones: ancho, alto y filas de texto ('O' = viva).
canon:  .byte 36, 9             # cañón de planeadores de Gosper
        .ascii "........................O..........."
        .ascii "......................O.O..........."
        .ascii "............OO......OO............OO"
        .ascii "...........O...O....OO............OO"
        .ascii "OO........O.....O...OO.............."
        .ascii "OO........O...O.OO....O.O..........."
        .ascii "..........O.....O.......O..........."
        .ascii "...........O...O...................."
        .ascii "............OO......................"
pulsar: .byte 13, 13
        .ascii "..OOO...OOO.."
        .ascii "............."
        .ascii "O....O.O....O"
        .ascii "O....O.O....O"
        .ascii "O....O.O....O"
        .ascii "..OOO...OOO.."
        .ascii "............."
        .ascii "..OOO...OOO.."
        .ascii "O....O.O....O"
        .ascii "O....O.O....O"
        .ascii "O....O.O....O"
        .ascii "............."
        .ascii "..OOO...OOO.."
planeador:
        .byte 3, 3
        .ascii ".O."
        .ascii "..O"
        .ascii "OOO"

        .align 2
tablero_a: .space 4356          # 66 × 66
tablero_b: .space 4356

        .text
# s0 = tablero actual   s1 = tablero siguiente   s2 = pantalla
# s3 = generación       s4 = tabla de colores
main:
        la   s0, tablero_a
        la   s1, tablero_b
        li   s2, PANTALLA
        li   s3, 0
        la   s4, colores

        la   a0, canon
        li   a1, 1
        li   a2, 2
        jal  dibuja_patron
        la   a0, pulsar
        li   a1, 46
        li   a2, 3
        jal  dibuja_patron
        la   a0, planeador
        li   a1, 4
        li   a2, 24
        jal  dibuja_patron
        la   a0, planeador
        li   a1, 14
        li   a2, 20
        jal  dibuja_patron
        la   a0, planeador
        li   a1, 52
        li   a2, 24
        jal  dibuja_patron
        jal  siembra_ruido

generacion:
        jal  cierra_toro
        jal  calcula

        addi s3, s3, 1
        li   t0, GPIO
        sw   s3, 8(t0)          # generación en el display
        li   t0, FB_CONTROL
        sw   zero, 12(t0)       # FB_COMMIT: fotograma listo

        mv   t0, s0             # el siguiente pasa a ser el actual
        mv   s0, s1
        mv   s1, t0

        li   t0, ENTRADA
        lw   t0, 4(t0)
        li   t1, ' '
        bne  t0, t1, generacion
        jal  siembra_ruido
        j    generacion

# ------------------------------------------------------------
# calcula: siguiente generación y sus colores.
#
# Recorre cada fila guardando la suma de tres columnas de tres
# celdas; al avanzar solo hay que leer la columna nueva.
#   a0, a1, a2 = columnas izquierda, central y derecha
#   a4 = celda central
# ------------------------------------------------------------
calcula:
        addi s5, s0, ANCHO+1    # celda (0,0) del tablero actual
        addi s6, s1, ANCHO+1    # la misma en el siguiente
        mv   s7, s2             # su píxel
        li   s8, 64             # filas pendientes
fila:
        lbu  t0, -ANCHO-1(s5)
        lbu  t1, -1(s5)
        lbu  t2, ANCHO-1(s5)
        add  a0, t0, t1
        add  a0, a0, t2
        lbu  t0, -ANCHO(s5)
        lbu  a4, 0(s5)
        lbu  t2, ANCHO(s5)
        add  a1, t0, a4
        add  a1, a1, t2
        addi s9, s5, 64         # fin de la fila
celda:
        lbu  t0, 1-ANCHO(s5)
        lbu  t1, 1(s5)
        lbu  t2, ANCHO+1(s5)
        add  a2, t0, t1
        add  a2, a2, t2
        add  t3, a0, a1
        add  t3, t3, a2
        sub  t3, t3, a4         # t3 = vecinas vivas
        # Vive con 3 vecinas, o con 2 si ya vivía: (vecinas | celda) == 3
        or   t3, t3, a4
        xori t3, t3, 3
        seqz t3, t3
        sb   t3, 0(s6)

        slli t4, a4, 1          # color = colores[anterior*2 + nuevo]
        or   t4, t4, t3
        slli t4, t4, 2
        add  t4, t4, s4
        lw   t4, 0(t4)
        mv   a0, a1             # las columnas se desplazan
        mv   a1, a2
        mv   a4, t1
        sw   t4, 0(s7)
        addi s5, s5, 1
        addi s6, s6, 1
        addi s7, s7, 4
        bne  s5, s9, celda

        addi s5, s5, ANCHO-64   # salta el marco
        addi s6, s6, ANCHO-64
        addi s8, s8, -1
        bnez s8, fila
        ret

# ------------------------------------------------------------
# cierra_toro: copia cada borde en el marco opuesto.
# ------------------------------------------------------------
cierra_toro:
        addi t0, s0, ANCHO      # filas 1..64: columnas del marco
        li   t1, 64
1:      lbu  t2, 64(t0)
        lbu  t3, 1(t0)
        sb   t2, 0(t0)
        sb   t3, 65(t0)
        addi t0, t0, ANCHO
        addi t1, t1, -1
        bnez t1, 1b
        # t0 apunta a la fila 65; la 0 es una copia de la 64 y la 65, de la 1.
        mv   t4, s0
        addi t5, t0, -ANCHO
        addi t6, s0, ANCHO
        li   t1, ANCHO/2        # de dos en dos bytes
2:      lh   t2, 0(t5)
        lh   t3, 0(t6)
        sh   t2, 0(t4)
        sh   t3, 0(t0)
        addi t4, t4, 2
        addi t5, t5, 2
        addi t6, t6, 2
        addi t0, t0, 2
        addi t1, t1, -1
        bnez t1, 2b
        ret

# ------------------------------------------------------------
# dibuja_patron(a0 = patrón, a1 = x, a2 = y)
# ------------------------------------------------------------
dibuja_patron:
        lbu  t0, 0(a0)          # ancho
        lbu  t1, 1(a0)          # alto
        addi a0, a0, 2
        li   t2, ANCHO
        addi a2, a2, 1
        mul  t2, a2, t2
        add  t2, t2, a1
        addi t2, t2, 1
        add  t2, t2, s0         # celda (x, y)
        li   t6, 'O'
1:      mv   t3, t0
        mv   t4, t2
2:      lbu  t5, 0(a0)
        xor  t5, t5, t6
        seqz t5, t5
        sb   t5, 0(t4)
        addi a0, a0, 1
        addi t4, t4, 1
        addi t3, t3, -1
        bnez t3, 2b
        addi t2, t2, ANCHO
        addi t1, t1, -1
        bnez t1, 1b
        ret

# ------------------------------------------------------------
# siembra_ruido: en las filas 38 a 59 da vida a una de cada
# cuatro celdas. Cada número aleatorio de 32 bits vale para 16.
# ------------------------------------------------------------
siembra_ruido:
        li   t0, ANCHO*39+1
        add  t0, t0, s0         # celda (0, 38)
        li   t1, 22             # filas
        li   t5, RNG
1:      li   t2, 4              # grupos de 16 celdas
2:      lw   t3, 0(t5)          # leer RNG_VALUE lo hace avanzar
        li   t4, 16
3:      andi t6, t3, 3
        bnez t6, 4f
        li   t6, 1
        sb   t6, 0(t0)
4:      srli t3, t3, 2
        addi t0, t0, 1
        addi t4, t4, -1
        bnez t4, 3b
        addi t2, t2, -1
        bnez t2, 2b
        addi t0, t0, ANCHO-64
        addi t1, t1, -1
        bnez t1, 1b
        ret
