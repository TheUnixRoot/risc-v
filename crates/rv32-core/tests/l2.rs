//! Caché L2 unificada: aciertos, desalojos en cadena, costes, AMAT y MMIO.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::cache::MemorySystem;
use rv32_core::config::{CacheConfig, L2Config, Mode, Replacement, SimConfig, WritePolicy};
use rv32_core::memory::{Memory, Segment, SegmentKind};
use rv32_core::simulator::{Simulator, StopReason};

fn l1(num_sets: u32) -> CacheConfig {
    CacheConfig {
        enabled: true,
        num_sets,
        ways: 1,
        line_size_bytes: 16,
        ..Default::default()
    }
}
fn l2(num_sets: u32, line_size_bytes: u32) -> L2Config {
    L2Config {
        enabled: true,
        num_sets,
        ways: 1,
        line_size_bytes,
        hit_penalty_cycles: 3,
        ram_miss_penalty_cycles: 20,
        ..Default::default()
    }
}
fn system(l1i: &CacheConfig, l1d: &CacheConfig, l2: &L2Config) -> MemorySystem {
    let mut ram = Memory::new(
        vec![Segment {
            kind: SegmentKind::Data,
            base: 0,
            size: 0x1_0000,
            writable: true,
            executable: true,
        }],
        true,
    );
    let bytes: Vec<u8> = (0..0x1_0000u32).map(|i| (i ^ (i >> 8)) as u8).collect();
    ram.write_bytes(0, &bytes);
    MemorySystem::new(ram, l1i, l1d).with_l2(l2)
}

#[test]
fn an_l1_miss_asks_l2_before_ram() {
    let mut s = system(&l1(4), &l1(1), &l2(16, 32));
    // Fallo en los dos niveles: consulta (3) + RAM (20). Luego, acierto en L1.
    assert_eq!(s.load(0x00, 4, 1).unwrap().1, 23);
    assert_eq!(s.load(0x04, 4, 2).unwrap().1, 0);
    // La otra mitad de la línea de 32 bytes de L2: falla L1 y acierta L2.
    assert_eq!(s.load(0x10, 4, 3).unwrap().1, 3);
    // Y al volver a la primera, igual.
    assert_eq!(s.load(0x00, 4, 4).unwrap().1, 3);
    let st = *s.l2().unwrap().stats();
    assert_eq!((st.accesses, st.hits, st.misses), (3, 2, 1));
    // Las instrucciones comparten la misma L2.
    assert_eq!(s.fetch(0x08, 5).unwrap().1, 3);
    assert_eq!(s.l2().unwrap().stats().accesses, 4);
    let last = s.l2().unwrap().last_access().unwrap();
    assert_eq!((last.cycle, last.hit, last.stall_cycles), (5, true, 3));
}

#[test]
fn dirty_lines_travel_l1_l2_ram() {
    let mut s = system(&CacheConfig::default(), &l1(1), &l2(1, 16));
    let old = s.ram.read_u32(0x40);
    s.store(0x40, 4, 0xCAFE_F00D, 1).unwrap();
    // Solo está en L1D.
    assert_eq!((s.ram.read_u32(0x40), s.peek(0x40, 4)), (old, 0xCAFE_F00D));
    assert_eq!(s.l2().unwrap().stats().writebacks, 0);
    // Otra línea la expulsa de L1D hacia L2. Coste: escribir en L2 (3, acierta), leer la nueva
    // (3) y, para hacerle sitio, L2 vuelca la sucia (20) y trae la otra (20).
    assert_eq!(s.load(0x80, 4, 2).unwrap().1, 46);
    assert_eq!(s.l1d().unwrap().stats().writebacks, 1);
    assert_eq!(s.l2().unwrap().stats().writebacks, 1);
    assert_eq!(s.ram.read_u32(0x40), 0xCAFE_F00D);
    assert_eq!(s.load(0x40, 4, 3).unwrap().0, 0xCAFE_F00D);

    // Con más sitio en L2 el dato se queda allí: la RAM sigue obsoleta y la vista es coherente.
    let mut s = system(&CacheConfig::default(), &l1(1), &l2(8, 16));
    s.store(0x40, 4, 1, 1).unwrap();
    s.load(0x80, 4, 2).unwrap();
    assert_eq!((s.ram.read_u32(0x40), s.peek(0x40, 4)), (old, 1));
    s.flush();
    assert_eq!(s.ram.read_u32(0x40), 1);
}

#[test]
fn write_through_levels() {
    let mut d = l1(1);
    d.write_policy = WritePolicy::WriteThrough;
    d.write_allocate = false;
    // L1 write-through sobre L2 write-back: L2 absorbe la escritura sin parar al procesador.
    let mut s = system(&CacheConfig::default(), &d, &l2(8, 16));
    let old = s.ram.read_u32(0x20);
    assert_eq!(s.store(0x20, 4, 5, 1), Ok(0));
    assert_eq!((s.ram.read_u32(0x20), s.peek(0x20, 4)), (old, 5));
    // L2 write-through: llega a RAM y un fallo de escritura no trae la línea.
    let mut c = l2(8, 16);
    c.write_policy = WritePolicy::WriteThrough;
    let mut s = system(&CacheConfig::default(), &d, &c);
    assert_eq!(s.store(0x20, 4, 5, 1), Ok(0));
    assert_eq!(s.ram.read_u32(0x20), 5);
    assert!(s.l2().unwrap().view().lines.iter().all(|l| !l.valid));
}

#[test]
fn lines_of_different_sizes() {
    // Línea de L1 (16) repartida en cuatro de L2 (4).
    let mut s = system(&CacheConfig::default(), &l1(1), &l2(64, 4));
    let expected = s.ram.read_u32(0x104);
    assert_eq!(s.load(0x104, 4, 1).unwrap(), (expected, 4 * 23));
    assert_eq!(s.l2().unwrap().stats().accesses, 4);
    // Sin L1, un acceso no alineado que cruza dos líneas de L2.
    let mut s = system(
        &CacheConfig::default(),
        &CacheConfig::default(),
        &l2(64, 16),
    );
    let expected = s.ram.read_u32(0x1E);
    assert_eq!(s.load(0x1E, 4, 1).unwrap(), (expected, 46));
    s.store(0x2E, 4, 0x0102_0304, 1).unwrap();
    assert_eq!(s.load(0x2E, 4, 2).unwrap(), (0x0102_0304, 6));
}

/// Memoria de referencia plana frente a L1D + L2 con accesos aleatorios.
#[test]
fn random_traffic_is_coherent() {
    let mut x = 0x9E37_79B9u32;
    let mut rnd = |n: u32| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x % n
    };
    let policies = [WritePolicy::WriteBack, WritePolicy::WriteThrough];
    let repl = [Replacement::Lru, Replacement::Fifo, Replacement::Random];
    for round in 0..300 {
        let d = CacheConfig {
            enabled: rnd(5) > 0,
            num_sets: 1 << rnd(3),
            ways: 1 + rnd(3),
            line_size_bytes: 4 << rnd(4),
            replacement: repl[rnd(3) as usize],
            write_policy: policies[rnd(2) as usize],
            write_allocate: rnd(2) == 0,
            miss_penalty_cycles: 1,
        };
        let c = L2Config {
            enabled: true,
            num_sets: 1 << rnd(4),
            ways: 1 + rnd(3),
            line_size_bytes: 4 << rnd(5),
            replacement: repl[rnd(3) as usize],
            write_policy: policies[rnd(2) as usize],
            ..Default::default()
        };
        let mut s = system(&CacheConfig::default(), &d, &c);
        let mut flat = vec![0u8; 0x1000];
        s.ram.read_bytes(0, &mut flat);
        for t in 0..600 {
            let width = [1, 2, 4][rnd(3) as usize];
            let addr = rnd(1020);
            let at = addr as usize..(addr + width) as usize;
            if rnd(2) == 0 {
                let v = rnd(u32::MAX);
                s.store(addr, width, v, t).unwrap();
                flat[at].copy_from_slice(&v.to_le_bytes()[..width as usize]);
            } else {
                let mut want = [0; 4];
                want[..width as usize].copy_from_slice(&flat[at]);
                let (got, _) = s.load(addr, width, t).unwrap();
                assert_eq!(got, u32::from_le_bytes(want), "ronda {round}: {d:?} {c:?}");
            }
        }
        let mut seen = vec![0u8; 0x1000];
        s.peek_bytes(0, &mut seen);
        assert!(seen == flat, "vista: {d:?} {c:?}");
        s.flush();
        s.ram.read_bytes(0, &mut seen);
        assert!(seen == flat, "RAM tras el volcado: {d:?} {c:?}");
    }
}

#[test]
fn mmio_bypasses_every_level() {
    let cfg = SimConfig {
        l1i: l1(64),
        l1d: l1(4),
        l2: l2(64, 32),
        ..Default::default()
    };
    let run = |body: &str| {
        let src = format!("li s0, 0x40000000\nli t0, 300\nb: {body}\naddi t0, t0, -1\nbnez t0, b");
        let mut s = Simulator::new(asm(&src), cfg.clone()).unwrap();
        assert_eq!(s.run(100_000), StopReason::Halted);
        let d = s.arch().sys.l1d().unwrap().stats().accesses;
        (d, *s.arch().sys.l2().unwrap().stats())
    };
    // Con y sin tráfico MMIO, L1D y L2 cuentan lo mismo (solo instrucciones en L2).
    assert_eq!(run("sw t0, 0(s0)\nlw t1, 0(s0)"), run("nop\nnop"));
    assert_eq!(run("nop\nnop").0, 0);
}

#[test]
fn live_metrics_and_amat() {
    let cfg = SimConfig {
        l1d: l1(1),
        l2: l2(16, 32),
        ..Default::default()
    };
    let src = ".data\nv: .space 64\n.text\nla s0, v\nlw t0, 0(s0)\nlw t0, 16(s0)\nlw t0, 20(s0)\nlw t0, 0(s0)";
    let mut s = Simulator::new(asm(src), cfg).unwrap();
    assert_eq!(s.view().soc.l2_cache.unwrap().amat_cycles, None);
    // Sin L1I, las instrucciones pasan por L2 y también cuentan.
    s.run(10_000);
    let v = s.view();
    let l2 = v.soc.l2_cache.unwrap();
    assert_eq!(l2.accesses, l2.hits + l2.misses);
    let miss = l2.misses as f64 / l2.accesses as f64;
    let expected = 3.0 + miss * 20.0;
    assert!((l2.amat_cycles.unwrap() - expected).abs() < 1e-9);
    // L1D falla 3 de 4: 1 + 0,75 × AMAT de L2.
    assert!((v.amat.data.unwrap() - (1.0 + 0.75 * expected)).abs() < 1e-9);
    assert!((v.amat.instruction.unwrap() - (1.0 + expected)).abs() < 1e-9);
    assert_eq!(v.l2.unwrap().lines.len(), 16);
    // Sin L2, el coste es la penalización de L1.
    let cfg = SimConfig {
        l1d: l1(1),
        ..Default::default()
    };
    let mut s = Simulator::new(asm(src), cfg).unwrap();
    s.run(10_000);
    assert_eq!(s.view().amat.data, Some(1.0 + 0.75 * 10.0));
    assert!(s.view().l2.is_none() && s.view().soc.l2_cache.is_none());
}

#[test]
fn l2_configuration() {
    let bad = |f: fn(&mut L2Config)| {
        let mut c = SimConfig::default();
        f(&mut c.l2);
        assert!(c.validate().unwrap_err().starts_with("L2: "), "{c:?}");
    };
    bad(|c| c.num_sets = 3);
    bad(|c| c.ways = 0);
    bad(|c| c.line_size_bytes = 2);
    bad(|c| c.hit_penalty_cycles = 1001);
    bad(|c| c.ram_miss_penalty_cycles = 1001);
    bad(|c| (c.num_sets, c.ways) = (2048, 2));
    // El JSON de un cliente de la v1, sin `l2`, sigue siendo válido.
    let mut v = serde_json::to_value(SimConfig::default()).unwrap();
    v.as_object_mut().unwrap().remove("l2");
    let c: SimConfig = serde_json::from_value(v).unwrap();
    assert_eq!(c, SimConfig::default());
}

#[test]
fn amat_counts_every_l2_lookup_of_a_long_l1_line() {
    let cfg = SimConfig {
        mode: Mode::Single,
        l1d: CacheConfig {
            line_size_bytes: 64,
            ..l1(1)
        },
        l2: l2(512, 4),
        ..Default::default()
    };
    // 32 lecturas en líneas distintas: cada fallo hace 16 consultas a L2 y todas van a RAM.
    let src = ".data\nv: .space 2048\n.text\nla s0, v\nli s1, 32\n\
        b: lw t0, 0(s0)\naddi s0, s0, 64\naddi s1, s1, -1\nbnez s1, b";
    let mut s = Simulator::new(asm(src), cfg).unwrap();
    s.run(1_000_000);
    let v = s.view();
    // Las instrucciones también usan L2, así que la media por consulta es la medida.
    let lookup = v.l2.unwrap().amat_cycles.unwrap();
    assert!((v.amat.data.unwrap() - (1.0 + 16.0 * lookup)).abs() < 1e-9);
    assert_eq!(s.metrics().dcache_stalls, 32 * 16 * 23);
}
