# 05 · Quicksort recursivo
#
# Ordena un vector con la partición de Lomuto. Cada llamada guarda ra y s0-s2 en la pila:
# abre la pestaña Memoria en «sp» para ver crecer y encoger los marcos.

.data
vector: .word 42, -7, 19, 3, 88, -55, 0, 23, 7, 64, -1, 15, 31, 2, 99, -20
.equ N, (. - vector) / 4
antes:  .asciz "Antes:   "
despues:.asciz "Después: "

.text
.globl main
main:
    addi    sp, sp, -16
    sw      ra, 12(sp)

    la      a0, antes
    call    imprimir

    la      a0, vector                  # primer elemento
    la      a1, vector + (N - 1) * 4    # último elemento
    call    quicksort

    la      a0, despues
    call    imprimir

    lw      ra, 12(sp)
    addi    sp, sp, 16
    li      a0, 0
    li      a7, 93
    ecall

# quicksort(a0 = primero, a1 = último): direcciones inclusivas
quicksort:
    bgeu    a0, a1, qs_ret              # 0 o 1 elementos
    addi    sp, sp, -16
    sw      ra, 12(sp)
    sw      s0, 8(sp)
    sw      s1, 4(sp)
    sw      s2, 0(sp)
    mv      s0, a0                      # primero
    mv      s1, a1                      # último

    lw      t0, 0(s1)                   # pivote = v[último]
    mv      s2, s0                      # frontera de los menores
    mv      t1, s0                      # cursor
particion:
    lw      t2, 0(t1)
    bge     t2, t0, no_menor
    lw      t3, 0(s2)                   # intercambia v[frontera] y v[cursor]
    sw      t2, 0(s2)
    sw      t3, 0(t1)
    addi    s2, s2, 4
no_menor:
    addi    t1, t1, 4
    bltu    t1, s1, particion

    lw      t3, 0(s2)                   # coloca el pivote en su sitio
    sw      t0, 0(s2)
    sw      t3, 0(s1)

    mv      a0, s0                      # mitad izquierda
    addi    a1, s2, -4
    call    quicksort
    addi    a0, s2, 4                   # mitad derecha
    mv      a1, s1
    call    quicksort

    lw      s2, 0(sp)
    lw      s1, 4(sp)
    lw      s0, 8(sp)
    lw      ra, 12(sp)
    addi    sp, sp, 16
qs_ret:
    ret

# imprimir(a0 = título): escribe el título y el vector
imprimir:
    li      a7, 4
    ecall
    la      t0, vector
    li      t1, N
imp_bucle:
    lw      a0, 0(t0)
    li      a7, 1
    ecall
    li      a0, ' '
    li      a7, 11
    ecall
    addi    t0, t0, 4
    addi    t1, t1, -1
    bnez    t1, imp_bucle
    li      a0, '\n'
    ecall
    ret
