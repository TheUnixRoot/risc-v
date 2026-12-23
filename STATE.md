# STATE — rv32-studio

> Protocolo anti-amnesia: leer este fichero antes de tocar nada y continuar por el primer hito sin marcar.

## Hitos
- [x] H0 · Workspace y esqueleto
- [x] H1 · Núcleo RV32IM + Zicsr + monociclo
- [x] H2 · Ensamblador, desensamblador, ELF32, ejemplos
- [x] H3 · Cachés, pipeline, snapshots y test de oro
- [x] H4 · Servidor axum + API REST + CLI
- [x] H5 · Interfaz web
- [x] H6 · Docker, cruzado Windows y CI
- [ ] H7 · Verificación integral, README, DONE.flag

## Decisiones de diseño
- **Mapa de memoria** (ensamblador): text `0x00400000` (solo lectura), data `0x10000000`, heap a continuación, pila hasta `0x80000000`. Los ELF usan sus propios `PT_LOAD`.
- **Cachés con datos reales**: en write-back la RAM queda obsoleta hasta el desalojo/flush; la vista de memoria de la UI es la coherente.
- **Excepciones precisas**: ECALL, CSR y trampas se resuelven en WB, de modo que lo especulativo nunca tiene efectos.
- **Saltos resueltos en EX** (2 ciclos). 1-bit/2-bit: BHT consultada en ID (1 ciclo si se predice tomado). BTB: predicción en IF (0 ciclos).
- **Pila de CPI**: cada burbuja lleva su causa, así `ciclos = instret + Σ burbujas` es un invariante testeado.
- **Time travel**: puntos de control cada 64 ticks + re-ejecución determinista, en vez de 2000 copias completas.
- **Sesiones**: cabecera `X-Session-Id` (una por pestaña); sin cabecera se usa la sesión `default`, cómoda para `curl`.
- Las lecturas de `cycle` dependen de la microarquitectura: los ejemplos no dejan ciclos en registros ni consola por defecto.
