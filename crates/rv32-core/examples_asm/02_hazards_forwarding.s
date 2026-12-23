# 02 · Riesgos de datos y forwarding
#
# El bucle encadena a propósito los tres casos clásicos:
#   (A) RAW consecutivo:      add -> add    EX->EX
#   (B) RAW a distancia dos:  add -> _ -> add    MEM->EX
#   (C) load-use:             lw  -> add    1 ciclo de stall aunque haya forwarding
#
# Ejecútalo con forwarding ON y OFF (Configuración) y compara el CPI.

.equ VUELTAS, 50

.data
vector: .word 3, 1, 4, 1, 5, 9, 2, 6
msg:    .asciz "Resultado: "

.text
.globl _start
_start:
    la      s0, vector
    li      s1, VUELTAS
    li      s2, 0               # acumulador

bucle:
    # (A) cada instrucción usa el resultado de la anterior
    addi    t0, s1, 7
    add     t1, t0, t0
    add     t2, t1, t0
    xor     t3, t2, t1

    # (B) el productor está dos instrucciones más arriba
    addi    t4, t3, 1
    addi    t5, s1, 3
    add     t6, t4, t5

    # (C) la carga no tiene el dato hasta el final de MEM
    andi    a1, s1, 7
    slli    a1, a1, 2
    add     a1, a1, s0
    lw      a2, 0(a1)
    add     s2, s2, a2          # load-use
    add     s2, s2, t6

    addi    s1, s1, -1
    bnez    s1, bucle

    la      a0, msg
    li      a7, 4
    ecall
    mv      a0, s2
    li      a7, 1
    ecall
    li      a0, '\n'
    li      a7, 11
    ecall
    li      a7, 10              # exit
    ecall
