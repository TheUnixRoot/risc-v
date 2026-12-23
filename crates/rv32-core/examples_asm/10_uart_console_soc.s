# ============================================================
#  10 · Consola por UART
# ============================================================
#  Pestaña «SoC & Pantalla 64×64» → «Modo Turbo Display», y escribe
#  en la terminal UART:
#     1  enciende los LEDs          0  los apaga
#     p  pinta un degradado RGB     c  borra la pantalla
#     cualquier otra tecla: eco
#
#  Sondeo (polling): el programa pregunta sin parar a UART_STATUS
#  si ha llegado algo. Compáralo con el ejemplo 09, donde es el
#  hardware quien avisa.
# ============================================================

        .eqv PANTALLA,   0x40000000
        .eqv FB_CONTROL, 0x40004000     # +8 = FB_CLEAR, +0xC = FB_COMMIT
        .eqv UART,       0x40020000     # +0 TX, +4 RX, +8 STATUS
        .eqv GPIO,       0x40030000     # +0 = LEDs
        .eqv RX_LISTO,   2              # bit de UART_STATUS

        .data
saludo: .ascii "\n== Consola UART de rv32-studio ==\n"
        .asciz "1/0: LEDs   p: degradado   c: borrar   otra: eco\n> "
m_si:   .asciz "LEDs encendidos\n> "
m_no:   .asciz "LEDs apagados\n> "
m_p:    .asciz "Degradado pintado\n> "
m_c:    .asciz "Pantalla borrada\n> "

        .text
main:
        li   s0, UART
        li   s1, GPIO
        li   s2, FB_CONTROL
        la   a0, saludo
        jal  escribe

espera:
        lw   t0, 8(s0)          # UART_STATUS
        andi t0, t0, RX_LISTO
        beqz t0, espera
        lw   s3, 4(s0)          # UART_RX saca el byte de la cola

        li   t0, '1'
        beq  s3, t0, enciende
        li   t0, '0'
        beq  s3, t0, apaga
        li   t0, 'c'
        beq  s3, t0, borra
        li   t0, 'p'
        beq  s3, t0, degradado
        sw   s3, 0(s0)          # eco
        j    espera

enciende:
        li   t0, 0xFFFF
        sw   t0, 0(s1)
        la   a0, m_si
        j    responde
apaga:
        sw   zero, 0(s1)
        la   a0, m_no
        j    responde
borra:
        sw   zero, 8(s2)        # FB_CLEAR
        sw   zero, 12(s2)       # FB_COMMIT
        la   a0, m_c
        j    responde

# Rojo según x, verde según y, azul según la diagonal.
degradado:
        li   t0, PANTALLA
        li   t1, 0              # y
1:      li   t2, 0              # x
2:      slli t3, t2, 18         # x*4 en el byte rojo
        slli t4, t1, 10         # y*4 en el verde
        add  t5, t1, t2
        slli t5, t5, 1
        xori t5, t5, 0xFF       # 255 - 2(x+y) en el azul
        or   t3, t3, t4
        or   t3, t3, t5
        sw   t3, 0(t0)
        addi t0, t0, 4
        addi t2, t2, 1
        li   t6, 64
        bne  t2, t6, 2b
        addi t1, t1, 1
        bne  t1, t6, 1b
        sw   zero, 12(s2)       # FB_COMMIT
        la   a0, m_p

responde:
        jal  escribe
        j    espera

# escribe(a0 = cadena terminada en 0)
escribe:
        lbu  t0, 0(a0)
        beqz t0, 1f
        sw   t0, 0(s0)          # UART_TX siempre está listo
        addi a0, a0, 1
        j    escribe
1:      ret
