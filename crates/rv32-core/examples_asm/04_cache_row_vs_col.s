# 04 · Localidad espacial: recorrido por filas frente a columnas
#
# Suma dos veces la misma matriz de 32x32 palabras (4 KiB). Por filas, los accesos son
# contiguos y cada fallo trae datos para los siguientes; por columnas, cada acceso salta
# 128 bytes y la línea se desaloja antes de volver a usarse.
#
# Activa L1D en Configuración y sigue la tasa de aciertos en la pestaña de cachés.
# Para medir cada recorrido por separado, cambia RECORRIDO:

.equ RECORRIDO, 0               # 0 = ambos, 1 = solo filas, 2 = solo columnas
.equ N, 32
.equ BYTES_FILA, N * 4

.data
msg_f:  .asciz "Suma por filas: "
msg_c:  .asciz "Suma por columnas: "
.align 6
matriz: .word 1 : 512           # primera mitad a 1
        .word 2 : 512           # segunda mitad a 2

.text
.globl _start
_start:
    li      s0, RECORRIDO
    li      t0, 2
    beq     s0, t0, columnas

# for (i) for (j) suma += matriz[i][j]
filas:
    la      t0, matriz
    li      t1, N * N
    li      s1, 0
f_bucle:
    lw      t2, 0(t0)
    addi    t0, t0, 4           # siguiente elemento de la fila
    addi    t1, t1, -1
    add     s1, s1, t2
    bnez    t1, f_bucle

    la      a0, msg_f
    mv      a1, s1
    call    informe
    li      t0, 1
    beq     s0, t0, fin

# for (j) for (i) suma += matriz[i][j]
columnas:
    la      t3, matriz          # inicio de la columna j
    li      t4, N               # columnas pendientes
    li      s2, 0
c_externo:
    mv      t0, t3
    li      t1, N               # filas pendientes
c_interno:
    lw      t2, 0(t0)
    addi    t0, t0, BYTES_FILA  # misma columna, fila siguiente
    addi    t1, t1, -1
    add     s2, s2, t2
    bnez    t1, c_interno
    addi    t3, t3, 4
    addi    t4, t4, -1
    bnez    t4, c_externo

    la      a0, msg_c
    mv      a1, s2
    call    informe

fin:
    li      a7, 10
    ecall

# informe(a0 = texto, a1 = valor)
informe:
    li      a7, 4
    ecall
    mv      a0, a1
    li      a7, 1
    ecall
    li      a0, '\n'
    li      a7, 11
    ecall
    ret
