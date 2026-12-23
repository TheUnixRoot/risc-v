# 03 · Predicción de saltos
#
# Fase 1: un salto casi siempre tomado. Los contadores de 2 bits lo aciertan casi siempre.
# Fase 2: un salto que alterna no tomado / tomado. El predictor de 1 bit falla casi
#         siempre y el de 2 bits, la mitad de las veces.
#
# Cambia el predictor en Configuración y observa los FLUSH del diagrama Gantt.

.equ VUELTAS, 64

.data
msg1:   .asciz "Predecible: "
msg2:   .asciz "\nAlternante: "

.text
.globl _start
_start:
    # --- Fase 1: patrón predecible -------------------------------------
    li      s0, VUELTAS
    li      s1, 0
fase1:
    addi    s1, s1, 3
    addi    s0, s0, -1
    bnez    s0, fase1           # T T T T ... T N

    # --- Fase 2: patrón alternante -------------------------------------
    li      s0, VUELTAS
    li      s2, 0
fase2:
    andi    t0, s0, 1
    bnez    t0, impar           # N T N T N T ...
    addi    s2, s2, 100         # iteraciones pares
impar:
    addi    s2, s2, 1
    addi    s0, s0, -1
    bnez    s0, fase2

    # --- Resultados ----------------------------------------------------
    la      a0, msg1
    li      a7, 4
    ecall
    mv      a0, s1
    li      a7, 1
    ecall
    la      a0, msg2
    li      a7, 4
    ecall
    mv      a0, s2
    li      a7, 1
    ecall
    li      a0, '\n'
    li      a7, 11
    ecall
    li      a7, 10
    ecall
