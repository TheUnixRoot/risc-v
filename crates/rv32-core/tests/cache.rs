//! Cachés: política de reemplazo, escritura, descomposición de direcciones y datos reales.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use rv32_core::cache::MemorySystem;
use rv32_core::config::{CacheConfig, Replacement, WritePolicy};
use rv32_core::memory::{Memory, Segment, SegmentKind};

fn system(cfg: CacheConfig) -> MemorySystem {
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
    MemorySystem::new(ram, &CacheConfig::default(), &cfg)
}

fn cfg(num_sets: u32, ways: u32) -> CacheConfig {
    CacheConfig {
        enabled: true,
        num_sets,
        ways,
        line_size_bytes: 16,
        ..Default::default()
    }
}

/// Aciertos (`h`) y fallos (`m`) de una secuencia de cargas.
fn pattern(s: &mut MemorySystem, addrs: &[u32]) -> String {
    addrs
        .iter()
        .map(|a| {
            s.load(*a, 4, 0).unwrap();
            if s.l1d().unwrap().last_access().unwrap().hit {
                'h'
            } else {
                'm'
            }
        })
        .collect()
}

#[test]
fn address_breakdown() {
    let mut s = system(cfg(8, 2));
    s.load(0x1234, 4, 3).unwrap();
    let c = s.l1d().unwrap();
    let a = c.last_access().unwrap();
    // 4 bits de offset, 3 de índice, 25 de etiqueta.
    assert_eq!((a.tag, a.index, a.offset), (0x1234 >> 7, 3, 4));
    assert_eq!((a.hit, a.cycle, a.stall_cycles), (false, 3, 10));
    let v = c.view();
    assert_eq!((v.tag_bits, v.index_bits, v.offset_bits), (25, 3, 4));
    assert_eq!(v.lines.len(), 16);
}

#[test]
fn direct_mapped_conflicts() {
    let mut s = system(cfg(4, 1));
    // 0x00 y 0x40 comparten conjunto; 0x10 no.
    assert_eq!(pattern(&mut s, &[0, 4, 0x40, 0, 0x10, 0x14, 0]), "mhmmmhh");
    let stats = s.l1d().unwrap().stats();
    assert_eq!((stats.hits, stats.misses, stats.evictions), (3, 4, 2));
}

#[test]
fn replacement_policies_differ() {
    // Totalmente asociativa de 2 vías. A B A C A: LRU conserva A, FIFO la expulsa.
    let seq = [0x00, 0x10, 0x00, 0x20, 0x00];
    let mut lru = system(cfg(1, 2));
    assert_eq!(pattern(&mut lru, &seq), "mmhmh");
    let mut c = cfg(1, 2);
    c.replacement = Replacement::Fifo;
    assert_eq!(pattern(&mut system(c.clone()), &seq), "mmhmm");
    c.replacement = Replacement::Random;
    let long: Vec<u32> = (0..200).map(|i| (i * 7 % 5) * 16).collect();
    // Aleatoria pero reproducible.
    assert_eq!(
        pattern(&mut system(c.clone()), &long),
        pattern(&mut system(c), &long)
    );
}

#[test]
fn lru_rank_marks_the_next_victim() {
    let mut s = system(cfg(1, 4));
    pattern(&mut s, &[0x00, 0x10, 0x20, 0x30, 0x00]);
    let ranks: Vec<u32> = s
        .l1d()
        .unwrap()
        .view()
        .lines
        .iter()
        .map(|l| l.lru_rank)
        .collect();
    assert_eq!(ranks, [0, 3, 2, 1]);
    pattern(&mut s, &[0x40]);
    let a = *s.l1d().unwrap().last_access().unwrap();
    assert_eq!((a.way, a.evicted_tag), (Some(1), Some(1)));
}

#[test]
fn write_back_defers_ram_until_eviction() {
    let mut s = system(cfg(1, 1));
    let before = s.ram.read_u32(0x20);
    s.store(0x20, 4, 0xAABB_CCDD, 1).unwrap();
    assert_eq!(s.ram.read_u32(0x20), before, "la RAM sigue obsoleta");
    assert_eq!(s.peek(0x20, 4), 0xAABB_CCDD, "la vista es coherente");
    assert!(s.l1d().unwrap().view().lines[0].dirty);
    s.load(0x80, 4, 2).unwrap();
    let a = *s.l1d().unwrap().last_access().unwrap();
    assert!(a.writeback && a.evicted_tag == Some(2) && a.stall_cycles == 20);
    assert_eq!(s.ram.read_u32(0x20), 0xAABB_CCDD);
}

#[test]
fn write_through_and_no_allocate() {
    let mut c = cfg(4, 1);
    c.write_policy = WritePolicy::WriteThrough;
    c.write_allocate = false;
    let mut s = system(c);
    assert_eq!(s.store(0x20, 2, 0xBEEF, 1), Ok(0));
    assert_eq!(s.ram.read_u32(0x20) as u16, 0xBEEF);
    let a = *s.l1d().unwrap().last_access().unwrap();
    assert_eq!((a.hit, a.way), (false, None));
    // Con la línea presente, el acierto actualiza caché y RAM y no la ensucia.
    s.load(0x20, 4, 2).unwrap();
    s.store(0x21, 1, 0x77, 3).unwrap();
    assert_eq!(s.load(0x20, 2, 4).unwrap(), (0x77EF, 0));
    assert_eq!(s.ram.read_u32(0x20) as u16, 0x77EF);
    assert!(s.l1d().unwrap().view().lines.iter().all(|l| !l.dirty));
}

#[test]
fn misaligned_access_touches_two_lines() {
    let mut s = system(cfg(4, 1));
    let expected = s.ram.read_u32(0x1E);
    assert_eq!(s.load(0x1E, 4, 0).unwrap(), (expected, 20));
    assert_eq!(s.l1d().unwrap().stats().accesses, 2);
    s.store(0x2E, 4, 0x0102_0304, 1).unwrap();
    s.flush();
    assert_eq!(s.ram.read_u32(0x2E), 0x0102_0304);
}

#[test]
fn write_log_records_old_and_new_values() {
    let mut s = system(cfg(4, 1));
    let old = s.peek(0x100, 1);
    s.store(0x100, 1, 0xFFFF_FF42, 9).unwrap();
    let w = *s.recent_writes().last().unwrap();
    assert_eq!(
        (w.cycle, w.addr, w.width, w.old, w.new),
        (9, 0x100, 1, old, 0x42)
    );
    for i in 0..100 {
        s.store(i, 1, i, 10).unwrap();
    }
    assert_eq!(s.recent_writes().count(), 32);
}

#[test]
fn configuration_limits() {
    let bad = |f: fn(&mut CacheConfig)| {
        let mut c = CacheConfig::default();
        f(&mut c);
        assert!(c.validate().is_err(), "{c:?}");
    };
    bad(|c| c.num_sets = 0);
    bad(|c| c.num_sets = 12);
    bad(|c| c.ways = 0);
    bad(|c| c.ways = 65);
    bad(|c| c.line_size_bytes = 2);
    bad(|c| c.line_size_bytes = 512);
    bad(|c| c.miss_penalty_cycles = 1001);
    bad(|c| (c.num_sets, c.ways) = (1024, 2));
    bad(|c| (c.num_sets, c.ways, c.line_size_bytes) = (1024, 1, 128));
    assert!(CacheConfig::default().validate().is_ok());
}
