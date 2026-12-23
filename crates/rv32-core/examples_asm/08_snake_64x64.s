# ============================================================
#  08 · Snake en la pantalla de 64×64
# ============================================================
#  Pestaña «SoC & Pantalla 64×64» → «Modo Turbo Display».
#
#  Controles: WASD, flechas o la cruceta. ENTER o ESPACIO
#  empiezan otra partida tras el Game Over.
#
#  Tablero de 16×16 casillas de 4×4 píxeles. Una casilla se
#  guarda en un byte: y*16 + x. El cuerpo es una cola circular de
#  256 casillas y «mapa» dice qué hay en cada una.
#
#  El ritmo lo marca el temporizador CLINT: WFI duerme hasta que
#  mtime llega a mtimecmp, sin usar interrupciones.
# ============================================================

        .eqv PANTALLA,   0x40000000
        .eqv FB_CONTROL, 0x40004000     # +8 = FB_CLEAR, +0xC = FB_COMMIT
        .eqv ENTRADA,    0x40010000     # +0 = INPUT_STATE, +4 = INPUT_LAST_KEY
        .eqv GPIO,       0x40030000     # +0 = LEDs, +8 = 7 segmentos
        .eqv RNG,        0x40040000
        .eqv MTIMECMP,   0x02004000
        .eqv MTIME,      0x0200BFF8

        .eqv PAUSA,      1200000        # ciclos por paso al empezar
        .eqv PAUSA_MIN,  500000         # y a máxima velocidad
        .eqv ACELERA,    35000          # menos por cada fruta

        .eqv C_FONDO,    0x00080C18
        .eqv C_CUERPO,   0x0020A040
        .eqv C_CABEZA,   0x00C0FF40
        .eqv C_FRUTA,    0x00FF3030
        .eqv C_MUERTE,   0x00500000

        .eqv LIBRE, 0
        .eqv SERPIENTE, 1
        .eqv FRUTA, 2

        .data
# Direcciones en el orden de los bits de INPUT_STATE: arriba,
# abajo, izquierda y derecha. La contraria es siempre dir ^ 1.
teclas: .ascii "wsad"
paso_x: .byte 0, 0, -1, 1
paso_y: .byte -1, 1, 0, 0
mapa:   .space 256
cuerpo: .space 256

        .text
# s0 = dirección     s1 = índice de la cabeza en «cuerpo»
# s2 = índice de la cola           s3 = puntos
# s4 = casilla de la cabeza        s5 = botones ya atendidos
# s6 = pausa entre pasos           s7 = mapa     s8 = cuerpo
main:
        la   s7, mapa
        la   s8, cuerpo
        li   t0, 0x80           # mie.MTIE: el temporizador despierta a WFI
        csrw mie, t0            # (mstatus.MIE sigue a 0: no interrumpe)

partida:
        li   t0, FB_CONTROL
        li   t1, C_FONDO
        sw   t1, 8(t0)          # FB_CLEAR
        mv   t0, s7             # vacía el mapa
        addi t1, s7, 256
1:      sw   zero, 0(t0)
        addi t0, t0, 4
        bne  t0, t1, 1b

        li   s0, 3              # hacia la derecha
        li   s2, 0
        li   s1, -1
        li   s3, 0
        li   s6, PAUSA
        li   t0, ENTRADA
        lw   s5, 0(t0)
        li   s4, 0x82           # cuerpo inicial: (2,8) a (5,8)
2:      jal  pon_cabeza
        li   t0, 0x85
        beq  s4, t0, 3f
        mv   a0, s4             # solo la última es la cabeza
        li   a1, C_CUERPO
        jal  pinta
        addi s4, s4, 1
        j    2b
3:      jal  pon_fruta
        jal  marcador

# ------------------------------------------------------------
bucle:
        jal  muestra_y_espera
        jal  lee_direccion

        # Casilla siguiente, comprobando los bordes.
        la   t0, paso_x
        add  t0, t0, s0
        lb   t1, 0(t0)          # dx
        lb   t2, 4(t0)          # dy (paso_y va justo detrás)
        andi t3, s4, 15
        srli t4, s4, 4
        add  t3, t3, t1
        add  t4, t4, t2
        or   t5, t3, t4
        andi t5, t5, -16        # x o y fuera de 0..15
        bnez t5, fin_partida
        slli t4, t4, 4
        or   s9, t4, t3         # casilla de destino

        add  t0, s7, s9
        lbu  s10, 0(t0)
        li   t1, FRUTA
        beq  s10, t1, avanza    # al comer crece: la cola no se mueve
        # La cola se retira antes de comprobar el choque: se puede
        # entrar en la casilla que deja libre.
        add  t0, s8, s2
        lbu  a0, 0(t0)
        add  t0, s7, a0
        sb   zero, 0(t0)
        addi s2, s2, 1
        andi s2, s2, 255
        li   a1, C_FONDO
        jal  pinta
        add  t0, s7, s9
        lbu  t0, 0(t0)
        bnez t0, fin_partida    # se muerde a sí misma

avanza:
        mv   a0, s4             # la antigua cabeza pasa a ser cuerpo
        li   a1, C_CUERPO
        jal  pinta
        mv   s4, s9
        jal  pon_cabeza
        li   t0, FRUTA
        bne  s10, t0, bucle

        addi s3, s3, 1
        li   t0, PAUSA_MIN
        ble  s6, t0, 1f
        li   t0, ACELERA
        sub  s6, s6, t0
1:      jal  marcador
        li   t0, 252            # tablero lleno: no cabe otra fruta
        beq  s3, t0, fin_partida
        jal  pon_fruta
        j    bucle

# ------------------------------------------------------------
# Game Over: una cortina roja baja por la pantalla y la serpiente
# parpadea hasta que se pide otra partida.
# ------------------------------------------------------------
fin_partida:
        li   s6, 60000
        li   s9, 0              # casilla
1:      add  t0, s7, s9
        lbu  t0, 0(t0)
        li   t1, SERPIENTE
        beq  t0, t1, 2f
        mv   a0, s9
        li   a1, C_MUERTE
        jal  pinta
2:      addi s9, s9, 1
        andi t0, s9, 15
        bnez t0, 1b
        jal  muestra_y_espera   # una fila por fotograma
        li   t0, 256
        bne  s9, t0, 1b

        li   s6, 400000
        li   t0, ENTRADA        # descarta lo pulsado hasta ahora
3:      lw   t1, 4(t0)
        bnez t1, 3b
        lw   s5, 0(t0)
        li   s10, 0x00FF2020
parpadea:
        li   s9, 0
4:      add  t0, s7, s9
        lbu  t0, 0(t0)
        li   t1, SERPIENTE
        bne  t0, t1, 5f
        mv   a0, s9
        mv   a1, s10
        jal  pinta
5:      addi s9, s9, 1
        li   t0, 256
        bne  s9, t0, 4b
        li   t0, 0x00FF2020 ^ 0x00902020
        xor  s10, s10, t0
        jal  muestra_y_espera

        li   t0, ENTRADA
        lw   t1, 4(t0)
        li   t2, ' '
        beq  t1, t2, partida
        li   t2, '\n'
        beq  t1, t2, partida
        lw   t1, 0(t0)          # o ACTION / START recién pulsados
        not  t2, s5
        and  t2, t2, t1
        mv   s5, t1
        andi t2, t2, 0x30
        bnez t2, partida
        j    parpadea

# ------------------------------------------------------------
# lee_direccion: actualiza s0 con la siguiente tecla de la cola o,
# si no hay, con un botón recién pulsado. Atender solo lo nuevo
# permite pulsar una dirección sin haber soltado la anterior.
# ------------------------------------------------------------
lee_direccion:
        li   t0, ENTRADA
        lw   t1, 0(t0)
        not  t2, s5
        and  t2, t2, t1         # botones que antes no estaban
        mv   s5, t1
        lw   t1, 4(t0)
        la   t3, teclas
        li   t4, 0
        li   t6, 4
1:      lbu  t5, 0(t3)
        beq  t5, t1, 3f
        addi t3, t3, 1
        addi t4, t4, 1
        bne  t4, t6, 1b
        li   t4, 0
2:      andi t5, t2, 1
        bnez t5, 3f
        srli t2, t2, 1
        addi t4, t4, 1
        bne  t4, t6, 2b
        ret                     # nada nuevo: sigue igual
3:      xori t5, t4, 1
        beq  t5, s0, 4f         # giro de 180°: no se permite
        mv   s0, t4
4:      ret

# ------------------------------------------------------------
# pon_cabeza: añade la casilla s4 al cuerpo y la pinta.
# ------------------------------------------------------------
pon_cabeza:
        addi s1, s1, 1
        andi s1, s1, 255
        add  t0, s8, s1
        sb   s4, 0(t0)
        add  t0, s7, s4
        li   t1, SERPIENTE
        sb   t1, 0(t0)
        mv   a0, s4
        li   a1, C_CABEZA
        j    pinta

# pon_fruta: en una casilla libre al azar.
pon_fruta:
        li   t0, RNG
1:      lw   a0, 0(t0)
        andi a0, a0, 255
        add  t1, s7, a0
        lbu  t2, 0(t1)
        bnez t2, 1b
        li   t2, FRUTA
        sb   t2, 0(t1)
        li   a1, C_FRUTA
        # continúa en pinta

# ------------------------------------------------------------
# pinta(a0 = casilla, a1 = color): bloque de 4×4 píxeles.
# ------------------------------------------------------------
pinta:
        andi t0, a0, 15
        srli t1, a0, 4
        slli t0, t0, 4          # x * 4 píxeles * 4 bytes
        slli t1, t1, 10         # y * 4 filas * 256 bytes
        li   t2, PANTALLA
        add  t2, t2, t0
        add  t2, t2, t1
        li   t3, 4
1:      sw   a1, 0(t2)
        sw   a1, 4(t2)
        sw   a1, 8(t2)
        sw   a1, 12(t2)
        addi t2, t2, 256
        addi t3, t3, -1
        bnez t3, 1b
        ret

# marcador: puntos en el display y un LED más por fruta (hasta 16).
marcador:
        li   t0, GPIO
        sw   s3, 8(t0)
        li   t1, 16
        mv   t2, s3
        ble  t2, t1, 1f
        mv   t2, t1
1:      li   t3, 1
        sll  t3, t3, t2
        addi t3, t3, -1
        sw   t3, 0(t0)
        ret

# muestra_y_espera: confirma el fotograma y duerme s6 ciclos.
muestra_y_espera:
        li   t0, FB_CONTROL
        sw   zero, 12(t0)
        li   t0, MTIME
1:      lw   t1, 0(t0)
        lw   t2, 4(t0)
        lw   t3, 0(t0)          # si la parte baja dio la vuelta, repite
        bltu t3, t1, 1b
        add  t3, t1, s6
        sltu t4, t3, t1
        add  t2, t2, t4
        li   t0, MTIMECMP
        li   t4, -1
        sw   t4, 0(t0)          # evita un valor intermedio en el pasado
        sw   t2, 4(t0)
        sw   t3, 0(t0)
        wfi
        ret
