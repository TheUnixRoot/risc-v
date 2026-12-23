# 06 · Producto matriz-vector con pesos ternarios
#
# Calcula y = W·x con pesos en {-1, 0, +1} de dos maneras:
#   (A) RV32I puro: cada fila guarda qué columnas suman y cuáles restan. No hay
#       multiplicaciones y los pesos nulos no cuestan nada.
#   (B) RV32M: matriz densa y un MUL por elemento.
#
# Imprime las instrucciones que retira cada versión, que no dependen del hardware simulado.
# Con VER_CICLOS a 1 imprime ciclos, que sí dependen (pruébalo con y sin forwarding).

.equ VER_CICLOS, 0
.equ FILAS, 8
.equ COLS, 16

.data
x:      .word -7, 26, -44, -37, -50, 22, -31, 18, -38, -4, 28, -47, -41, -24, 28, -2

# Dos listas por fila, terminadas en -1: desplazamientos (4·j) de los pesos +1 y de los -1
ternaria:
        .byte 52, -1
        .byte 4, 12, 24, 32, 40, 44, 56, 60, -1
        .byte 4, 16, 24, 44, -1
        .byte 20, 32, 36, 48, -1
        .byte 40, 60, -1
        .byte 4, 8, 12, 48, -1
        .byte 8, 20, 40, 48, -1
        .byte 12, 24, 32, -1
        .byte 8, 12, 36, 40, -1
        .byte 24, 56, -1
        .byte 12, 28, 44, 48, 52, -1
        .byte 0, 4, 8, 16, 20, 32, -1
        .byte 4, 8, 56, -1
        .byte 12, 16, 20, 24, 40, -1
        .byte 16, 20, 24, 28, -1
        .byte 12, 40, 48, 52, 56, 60, -1

# Los mismos pesos en formato denso
densa:
        .byte  0, -1,  0, -1,  0,  0, -1,  0, -1,  0, -1, -1,  0,  1, -1, -1
        .byte  0,  1,  0,  0,  1, -1,  1,  0, -1, -1,  0,  1, -1,  0,  0,  0
        .byte  0, -1, -1, -1,  0,  0,  0,  0,  0,  0,  1,  0, -1,  0,  0,  1
        .byte  0,  0,  1, -1,  0,  1, -1,  0, -1,  0,  1,  0,  1,  0,  0,  0
        .byte  0,  0,  1,  1,  0,  0, -1,  0,  0,  1,  1,  0,  0,  0, -1,  0
        .byte -1, -1, -1,  1, -1, -1,  0,  1, -1,  0,  0,  1,  1,  1,  0,  0
        .byte  0,  1,  1, -1, -1, -1, -1,  0,  0,  0, -1,  0,  0,  0,  1,  0
        .byte  0,  0,  0, -1,  1,  1,  1,  1,  0,  0, -1,  0, -1, -1, -1, -1

.align 2
y_ter:  .space FILAS * 4
y_mul:  .space FILAS * 4

m_y:    .asciz "y = "
m_ter:  .asciz "\nTernaria RV32I: "
m_mul:  .asciz "\nMultiplicación RV32M: "
m_ins:  .asciz " instrucciones"
m_cic:  .asciz " ciclos"
m_ok:   .asciz "\nResultados idénticos\n"
m_mal:  .asciz "\nERROR: los resultados difieren\n"

.text
.globl _start
_start:
    call    contador
    mv      s0, a0
    call    gemv_ternaria
    call    contador
    sub     s0, a0, s0          # coste de (A)

    call    contador
    mv      s1, a0
    call    gemv_mul
    call    contador
    sub     s1, a0, s1          # coste de (B)

    # Compara e imprime y
    la      a0, m_y
    li      a7, 4
    ecall
    la      s2, y_ter
    la      s3, y_mul
    li      s4, FILAS
    li      s5, 0               # diferencias acumuladas
comparar:
    lw      a0, 0(s2)
    lw      t1, 0(s3)
    xor     t2, a0, t1
    or      s5, s5, t2
    li      a7, 1
    ecall
    li      a0, ' '
    li      a7, 11
    ecall
    addi    s2, s2, 4
    addi    s3, s3, 4
    addi    s4, s4, -1
    bnez    s4, comparar

    la      a0, m_ter
    mv      a1, s0
    call    informe
    la      a0, m_mul
    mv      a1, s1
    call    informe

    la      a0, m_ok
    beqz    s5, veredicto
    la      a0, m_mal
veredicto:
    li      a7, 4
    ecall
    # Los ciclos dependen del hardware: no los dejamos en los registros.
    li      s0, 0
    li      s1, 0
    li      a1, 0
    snez    a0, s5
    li      a7, 93
    ecall

# (A) Solo sumas y restas ------------------------------------------------
gemv_ternaria:
    la      a1, ternaria
    la      a2, x
    la      a3, y_ter
    li      a4, FILAS
t_fila:
    li      t2, 0               # acumulador
    lb      t0, 0(a1)
    bltz    t0, t_menos
t_suma:                         # pesos +1
    add     t0, t0, a2
    lw      t1, 0(t0)
    addi    a1, a1, 1
    lb      t0, 0(a1)
    add     t2, t2, t1
    bgez    t0, t_suma
t_menos:
    addi    a1, a1, 1           # salta el terminador
    lb      t0, 0(a1)
    bltz    t0, t_guarda
t_resta:                        # pesos -1
    add     t0, t0, a2
    lw      t1, 0(t0)
    addi    a1, a1, 1
    lb      t0, 0(a1)
    sub     t2, t2, t1
    bgez    t0, t_resta
t_guarda:
    addi    a1, a1, 1
    sw      t2, 0(a3)
    addi    a3, a3, 4
    addi    a4, a4, -1
    bnez    a4, t_fila
    ret

# (B) Un MUL por elemento --------------------------------------------------
gemv_mul:
    la      a1, densa
    la      a3, y_mul
    li      a4, FILAS
m_fila:
    la      a2, x
    li      a5, COLS
    li      t2, 0
m_col:
    lb      t0, 0(a1)
    lw      t1, 0(a2)
    addi    a1, a1, 1
    mul     t0, t0, t1
    addi    a2, a2, 4
    addi    a5, a5, -1
    add     t2, t2, t0
    bnez    a5, m_col
    sw      t2, 0(a3)
    addi    a3, a3, 4
    addi    a4, a4, -1
    bnez    a4, m_fila
    ret

# contador() -> a0 = instret o cycle, según VER_CICLOS
contador:
    li      t0, VER_CICLOS
    bnez    t0, por_ciclos
    rdinstret a0
    ret
por_ciclos:
    rdcycle a0
    ret

# informe(a0 = texto, a1 = coste)
informe:
    li      a7, 4
    ecall
    mv      a0, a1
    li      a7, 1
    ecall
    la      a0, m_ins
    li      t0, VER_CICLOS
    beqz    t0, unidad
    la      a0, m_cic
unidad:
    li      a7, 4
    ecall
    ret
