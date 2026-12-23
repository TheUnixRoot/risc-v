//! Cargador ELF32: binario real de clang y ficheros dañados.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::run_single;
use rv32_core::elf::load;
use rv32_core::machine::Halt;
use rv32_core::program::ProgramKind;

const PRIMES: &[u8] = include_bytes!("fixtures/primes.elf");

fn patched(edits: &[(usize, &[u8])]) -> Vec<u8> {
    let mut b = PRIMES.to_vec();
    for (at, bytes) in edits {
        b[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    b
}

#[test]
fn runs_a_clang_binary() {
    let p = load(PRIMES).expect("ELF válido");
    assert_eq!(p.kind, ProgramKind::Elf);
    assert_eq!(p.entry, p.symbols["_start"]);
    let first = p.listing.iter().find(|l| l.pc == p.entry).expect("entrada");
    assert_eq!(first.label.as_deref(), Some("_start"));
    assert!(p.listing.iter().all(|l| !l.disasm.starts_with(".word")));

    let m = run_single(&p);
    assert_eq!(
        m.arch.console.text(),
        "primos: 2 3 5 7 11 13 17 19 23 29 31 37 41 43 47 53 59 61 67 71 73 79 83 89 97"
    );
    assert_eq!(m.arch.halt, Some(Halt::Exit { code: 75 }));
}

#[test]
fn works_without_section_headers() {
    // e_shoff = 0 y e_shnum = 0, como un binario pasado por sstrip.
    let p = load(&patched(&[(32, &[0; 4]), (48, &[0; 2])])).expect("ELF válido");
    assert!(p.symbols.is_empty());
    assert!(!p.listing.is_empty());
    assert_eq!(run_single(&p).arch.halt, Some(Halt::Exit { code: 75 }));
}

#[test]
fn rejects_unsupported_files_with_a_reason() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (b"hola".to_vec(), "firma"),
        (patched(&[(4, &[2])]), "64 bits"),
        (patched(&[(5, &[2])]), "little-endian"),
        (patched(&[(18, &[62, 0])]), "se esperaba RISC-V"),
        (patched(&[(16, &[1, 0])]), "sin enlazar"),
        (patched(&[(16, &[3, 0])]), "dinámico"),
        (patched(&[(36, &[1])]), "comprimidas"),
        (patched(&[(24, &[2])]), "alineado"),
        (patched(&[(24, &[0, 0, 0, 0x50])]), "segmento ejecutable"),
        (patched(&[(44, &[0, 0])]), "PT_LOAD"),
        (patched(&[(28, &[0xF0, 0xFF, 0xFF, 0xFF])]), "truncado"),
        (PRIMES[..20].to_vec(), "truncado"),
    ];
    for (bytes, reason) in cases {
        let e = load(&bytes).expect_err(reason).to_string();
        assert!(e.contains(reason), "esperaba «{reason}», obtuve «{e}»");
    }
}

#[test]
fn never_panics_on_corrupted_files() {
    let mut seed = 0xACE1_u32;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for len in 0..PRIMES.len().min(300) {
        let _ = load(&PRIMES[..len]);
    }
    let headers: Vec<usize> = (0..256).chain(PRIMES.len() - 600..PRIMES.len()).collect();
    for _ in 0..20_000 {
        let mut b = PRIMES.to_vec();
        for _ in 0..1 + rnd(4) {
            b[headers[rnd(headers.len())]] = [0, 1, 0x7F, 0x80, 0xFF, rnd(256) as u8][rnd(6)];
        }
        let _ = load(&b);
    }
}
