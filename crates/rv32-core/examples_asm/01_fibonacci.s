# 01 · Fibonacci iterativo
#
# Imprime los 20 primeros términos de la sucesión.
# Fíjate en:
#   - el salto hacia atrás al final del bucle, que se toma 19 veces y falla una;
#   - la cadena de dependencias t0 -> t1 -> t2, resuelta con forwarding.

.equ N, 20

.data
titulo:     .asciz "Fibonacci: "
separador:  .asciz ", "

.text
.globl _start
_start:
    la      a0, titulo
    li      a7, 4               # imprimir cadena
    ecall

    li      s0, 0               # F(i)
    li      s1, 1               # F(i+1)
    li      s2, N               # términos pendientes

bucle:
    mv      a0, s0
    li      a7, 1               # imprimir entero
    ecall

    add     t0, s0, s1          # F(i+2) = F(i) + F(i+1)
    mv      s0, s1
    mv      s1, t0

    addi    s2, s2, -1
    beqz    s2, fin

    la      a0, separador
    li      a7, 4
    ecall
    j       bucle

fin:
    li      a0, '\n'
    li      a7, 11              # imprimir carácter
    ecall
    li      a0, 0
    li      a7, 93              # exit(0)
    ecall
