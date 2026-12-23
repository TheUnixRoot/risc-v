// Fixture de pruebas del cargador ELF. Se compila con scripts/build_fixtures.sh.
static int sieve[100];          // .bss
static const char title[] = "primos:"; // .rodata
int scale = 3;                  // .data

static long ecall1(long a0, long n) {
    register long r0 asm("a0") = a0;
    register long r7 asm("a7") = n;
    asm volatile("ecall" : "+r"(r0) : "r"(r7) : "memory");
    return r0;
}

int count_primes(int limit) {
    int count = 0;
    for (int i = 2; i < limit; i++) {
        if (sieve[i]) continue;
        count++;
        ecall1(' ', 11);
        ecall1(i, 1);
        for (int j = i * i; j < limit; j += i) sieve[j] = 1;
    }
    return count;
}

void _start(void) {
    ecall1((long)title, 4);
    int n = count_primes(100);
    ecall1(n * scale, 93);
}
