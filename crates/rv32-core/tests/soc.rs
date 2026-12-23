//! Periféricos MMIO del SoC, desde el bus y desde programas en los dos motores.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::cache::MemorySystem;
use rv32_core::config::{CacheConfig, Mode, SimConfig};
use rv32_core::machine::{Halt, Trap};
use rv32_core::memory::{
    MemFault, Memory, DATA_BASE, DATA_MAX, HEAP_SIZE, STACK_SIZE, STACK_TOP, TEXT_BASE, TEXT_MAX,
};
use rv32_core::simulator::{Simulator, StopReason};
use rv32_core::soc::*;

/// Bus sin RAM: solo periféricos, con L1D activa para comprobar que no interviene.
fn bus() -> MemorySystem {
    let l1d = CacheConfig {
        enabled: true,
        ..Default::default()
    };
    MemorySystem::new(Memory::new(vec![], false), &CacheConfig::default(), &l1d)
}
fn lw(s: &mut MemorySystem, a: u32) -> u32 {
    let (v, stall) = s.load(a, 4, 0).unwrap();
    assert_eq!(stall, 0);
    v
}
fn sw(s: &mut MemorySystem, a: u32, v: u32) {
    assert_eq!(s.store(a, 4, v, 0), Ok(0));
}

fn engines() -> [SimConfig; 2] {
    [Mode::Single, Mode::Pipeline].map(|mode| {
        let mut c = SimConfig {
            mode,
            ..Default::default()
        };
        c.l1i.enabled = mode == Mode::Pipeline;
        c.l1d.enabled = mode == Mode::Pipeline;
        c
    })
}

#[test]
fn windows_do_not_overlap_program_memory() {
    let s = bus();
    for (base, size) in [
        (TEXT_BASE, TEXT_MAX),
        (DATA_BASE, DATA_MAX),
        (DATA_BASE + DATA_MAX, HEAP_SIZE),
        (STACK_TOP - STACK_SIZE, STACK_SIZE),
    ] {
        for a in (base..base + size).step_by(4096) {
            assert!(!s.soc.claims(a) && !s.soc.claims(a + 4095), "{a:#x}");
        }
    }
    // Con el mapa de un programa ensamblado siguen activas todas.
    let sim = Simulator::new(asm("nop"), SimConfig::default()).unwrap();
    for a in [MTIME, FB_BASE, INPUT_STATE, UART_TX, GPIO_LEDS, RNG_VALUE] {
        assert!(sim.arch().sys.soc.claims(a), "{a:#x}");
    }
}

#[test]
fn a_program_segment_hides_the_peripheral_below() {
    use rv32_core::memory::{Segment, SegmentKind};
    let ram = Memory::new(
        vec![Segment {
            kind: SegmentKind::Data,
            base: 0x4000_1000,
            size: 0x100,
            writable: true,
            executable: false,
        }],
        false,
    );
    let off = CacheConfig::default();
    let mut s = MemorySystem::new(ram, &off, &off);
    sw(&mut s, 0x4000_1000, 7);
    assert_eq!(s.ram.read_u32(0x4000_1000), 7);
    assert!(s.load(FB_WIDTH, 4, 0).is_err());
    sw(&mut s, GPIO_LEDS, 1);
    assert_eq!(s.soc.leds(), 1);
}

#[test]
fn framebuffer_pixels_and_control() {
    let mut s = bus();
    assert_eq!((lw(&mut s, FB_WIDTH), lw(&mut s, FB_HEIGHT)), (64, 64));
    let at = |x: u32, y: u32| FB_BASE + (y * 64 + x) * 4;
    sw(&mut s, at(3, 2), 0x0011_2233);
    sw(&mut s, at(63, 63), 0x00FF_00FF);
    assert_eq!(s.soc.live_pixels()[2 * 64 + 3], 0x0011_2233);
    assert_eq!(s.soc.live_pixels()[4095], 0x00FF_00FF);

    // Bytes y medias palabras, en ambos sentidos.
    s.store(at(3, 2) + 1, 1, 0xAA, 0).unwrap();
    s.store(at(3, 2) + 2, 2, 0xFFFF_00BB, 0).unwrap();
    assert_eq!(lw(&mut s, at(3, 2)), 0x00BB_AA33);
    assert_eq!(s.load(at(3, 2) + 1, 1, 0).unwrap().0, 0xAA);
    assert_eq!(s.load(at(3, 2) + 2, 2, 0).unwrap().0, 0xBB);

    // Sin FB_COMMIT la pantalla es el búfer en directo.
    assert_eq!(s.soc.screen(), s.soc.live_pixels());
    sw(&mut s, FB_CLEAR, 0x0000_00FF);
    assert!(s.soc.live_pixels().iter().all(|p| *p == 0xFF));
    assert_eq!(lw(&mut s, FB_FRAME_COUNT), 0);
    sw(&mut s, FB_COMMIT, 1);
    assert_eq!(lw(&mut s, FB_FRAME_COUNT), 1);
    // Después, la pantalla conserva el fotograma confirmado mientras se dibuja el siguiente.
    sw(&mut s, at(0, 0), 0x1234);
    assert_eq!((s.soc.screen()[0], s.soc.live_pixels()[0]), (0xFF, 0x1234));
    sw(&mut s, FB_COMMIT, 1);
    assert_eq!((s.soc.screen()[0], s.soc.frames()), (0x1234, 2));
}

#[test]
fn bus_errors() {
    let mut s = bus();
    for (addr, width) in [(FB_WIDTH, 4), (INPUT_STATE, 4), (GPIO_SWITCHES, 1)] {
        assert!(
            matches!(s.store(addr, width, 1, 0), Err(MemFault::Protection { .. })),
            "{addr:#x}"
        );
    }
    for addr in [0x4000_4014, 0x4001_0008, 0x4004_0008, 0x0200_0000] {
        assert!(matches!(s.load(addr, 4, 0), Err(MemFault::Unmapped { .. })));
    }
    // Los registros exigen alineación aunque la RAM admita accesos desalineados.
    let off = CacheConfig::default();
    let mut lax = MemorySystem::new(Memory::new(vec![], true), &off, &off);
    assert!(matches!(
        lax.load(GPIO_LEDS + 1, 4, 0),
        Err(MemFault::Misaligned { .. })
    ));
    // No se puede ejecutar código desde un periférico.
    assert!(s.fetch(FB_BASE, 0).is_err());
    // Los registros de solo escritura leen 0.
    for a in [FB_CLEAR, FB_COMMIT, UART_TX, RNG_SEED] {
        assert_eq!(lw(&mut s, a), 0);
    }
}

#[test]
fn clint_timer() {
    let mut s = bus();
    s.soc.now = u64::MAX - 1;
    assert_eq!(s.soc.pending_interrupts(), 0);
    s.soc.now = 0x1_0000_0005;
    assert_eq!((lw(&mut s, MTIME), lw(&mut s, MTIME + 4)), (5, 1));
    sw(&mut s, MTIMECMP + 4, 1);
    sw(&mut s, MTIMECMP, 10);
    s.soc.now = 0x1_0000_0009;
    assert_eq!(s.soc.pending_interrupts(), 0);
    s.soc.now += 1;
    assert_eq!(s.soc.pending_interrupts(), MIP_TIMER);
    // Escribir mtime lo desplaza y sigue contando desde ahí.
    sw(&mut s, MTIME + 4, 0);
    sw(&mut s, MTIME, 100);
    assert_eq!(s.soc.mtime(), 100);
    s.soc.now += 7;
    assert_eq!(lw(&mut s, MTIME), 107);
}

#[test]
fn uart_fifo() {
    let mut s = bus();
    assert_eq!((lw(&mut s, UART_STATUS), lw(&mut s, UART_RX)), (1, 0));
    assert_eq!(s.soc.uart_receive(b"ab"), 2);
    assert_eq!(s.soc.pending_interrupts(), MIP_EXTERNAL);
    assert_eq!(lw(&mut s, UART_STATUS), 3);
    // Inspeccionar no consume.
    assert_eq!(s.peek(UART_RX, 4), b'a' as u32);
    assert_eq!(lw(&mut s, UART_RX), b'a' as u32);
    assert_eq!(s.load(UART_RX, 1, 0).unwrap().0, b'b' as u32);
    assert_eq!((lw(&mut s, UART_RX), lw(&mut s, UART_STATUS)), (0, 1));
    assert_eq!(s.soc.pending_interrupts(), 0);
    for b in "¡Hola!".bytes() {
        s.store(UART_TX, 1, b as u32, 0).unwrap();
    }
    assert_eq!(s.soc.view().uart_tx_log, "¡Hola!");
    // Ni la FIFO ni el registro de salida crecen sin límite.
    assert_eq!(s.soc.uart_receive(&[1; 5000]), UART_RX_FIFO);
    for i in 0..50_000 {
        sw(&mut s, UART_TX, i);
    }
    assert!(s.soc.uart_log().len() <= UART_LOG);
    assert_eq!(s.soc.uart_log().last(), Some(&(49_999u32 as u8)));
    assert_eq!(s.soc.view().uart_tx_total, 50_007);
}

#[test]
fn input_gpio_and_prng() {
    let mut s = bus();
    s.soc.set_buttons(0xFFFF_FFC5);
    assert_eq!(lw(&mut s, INPUT_STATE), 5);
    s.soc.push_key(b'w');
    s.soc.push_key(0);
    s.soc.push_key(b' ');
    let keys = [0; 3].map(|_| lw(&mut s, INPUT_LAST_KEY));
    assert_eq!(keys, [b'w' as u32, b' ' as u32, 0]);
    for k in 1..=100 {
        s.soc.push_key(k);
    }
    assert_eq!(lw(&mut s, INPUT_LAST_KEY), 101 - KEY_QUEUE as u32);

    s.soc.set_switches(0xA5);
    assert_eq!(lw(&mut s, GPIO_SWITCHES), 0xA5);
    sw(&mut s, GPIO_LEDS, 0xFFFF_1234);
    assert_eq!(lw(&mut s, GPIO_LEDS), 0x1234);
    s.store(GPIO_LEDS + 1, 1, 0xFF, 0).unwrap();
    assert_eq!(lw(&mut s, GPIO_LEDS), 0xFF34);
    sw(&mut s, GPIO_SEVEN_SEG, 0x8000_BEEF);
    assert_eq!(s.soc.seven_seg(), 0x8000_BEEF);

    // xorshift32: 1 → 270369 → 67634689 (Marsaglia, 13/17/5).
    let first = lw(&mut s, RNG_VALUE);
    sw(&mut s, RNG_SEED, 1);
    assert_eq!(s.peek(RNG_VALUE, 4), 270_369);
    assert_eq!(
        (lw(&mut s, RNG_VALUE), lw(&mut s, RNG_VALUE)),
        (270_369, 67_634_689)
    );
    // La semilla 0 bloquearía el generador: restaura la inicial.
    sw(&mut s, RNG_SEED, 0);
    assert_eq!(lw(&mut s, RNG_VALUE), first);
}

#[test]
fn mmio_never_touches_the_data_cache() {
    let src = "li s0, 0x40000000\nli s1, 0x40030000\nli t0, 200\n\
        b: sw t0, 0(s0)\nlw t1, 0(s0)\nsb t0, 1(s1)\nlw t2, 0(s1)\naddi s0, s0, 4\naddi t0, t0, -1\nbnez t0, b";
    for cfg in engines() {
        let mut s = Simulator::new(asm(src), cfg.clone()).unwrap();
        assert_eq!(s.run(100_000), StopReason::Halted);
        if let Some(c) = s.arch().sys.l1d() {
            assert_eq!(c.stats().accesses, 0);
        }
        assert_eq!(s.metrics().dcache_stalls, 0);
        assert_eq!(s.arch().sys.soc.live_pixels()[..3], [200, 199, 198]);
        assert_eq!(s.arch().sys.soc.leds(), 0x0100);
        assert_eq!(s.arch().sys.ram.nonzero_pages().len(), 1, "solo .text");
    }
}

#[test]
fn squashed_and_faulting_accesses_have_no_side_effects() {
    // Lecturas destructivas y escrituras en el camino erróneo de un salto y tras una excepción.
    let src = "li s0, 0x40020000\nli s1, 0x40040000\nli s2, 0x40000000\nli t0, 3\n\
        b: addi t0, t0, -1\nbnez t0, b\nlw a0, 4(s0)\nbeqz zero, ok\n\
        lw t1, 4(s0)\nlw t1, 0(s1)\nsw t0, 0(s0)\n\
        ok: lw a1, 4(s0)\n.word 0\nlw t2, 4(s0)\nsw t0, 0x400(s2)\nsw t0, 0(s0)";
    for forwarding in [true, false] {
        for mut cfg in engines() {
            cfg.forwarding = forwarding;
            let mut s = Simulator::new(asm(src), cfg).unwrap();
            s.with_soc(|soc| soc.uart_receive(b"xyz"));
            assert_eq!(s.run(10_000), StopReason::Halted);
            let a = s.arch();
            assert_eq!((a.regs[10], a.regs[11]), (b'x' as u32, b'y' as u32));
            let v = a.sys.soc.view();
            assert_eq!((v.uart_rx_pending, v.uart_tx_total), (1, 0));
            assert_eq!(v.rng_state, RNG_DEFAULT_SEED);
            assert!(a.sys.soc.live_pixels().iter().all(|p| *p == 0));
        }
    }
}

#[test]
fn mmio_faults_are_precise() {
    for cfg in engines() {
        let mut s = Simulator::new(
            asm("li t0, 0x40010000\nli t1, 5\nsw t1, 0(t0)\nli t1, 6"),
            cfg,
        )
        .unwrap();
        assert_eq!(s.run(100), StopReason::Halted);
        assert!(matches!(
            s.halt(),
            Some(Halt::Trap {
                trap: Trap::Memory(MemFault::Protection {
                    addr: INPUT_STATE,
                    ..
                }),
                ..
            })
        ));
        assert_eq!(s.arch().regs[6], 5);
    }
}

#[test]
fn external_inputs_survive_stepping_back() {
    // Acumula en s1 cada tecla recibida.
    let src = "li s0, 0x40010000\nb: lw t0, 4(s0)\nslli s1, s1, 1\nadd s1, s1, t0\nj b";
    for cfg in engines() {
        let mut s = Simulator::new(asm(src), cfg).unwrap();
        s.step(100);
        s.with_soc(|soc| soc.push_key(9));
        s.step(37);
        s.with_soc(|soc| soc.set_buttons(3));
        s.with_soc(|soc| soc.push_key(5));
        let (tick, regs) = (s.tick_count(), s.arch().regs);
        s.step(50);
        assert_eq!(s.step_back(50), 50);
        assert_eq!((s.tick_count(), s.arch().regs), (tick, regs));
        assert_eq!(s.arch().sys.soc.buttons(), 3);
        // Antes de la segunda entrada, pero después de la primera.
        s.step_back(10);
        assert_eq!(s.arch().sys.soc.buttons(), 0);
        assert_ne!(s.arch().regs[9], 0);
        s.step_back(1000);
        assert_eq!((s.tick_count(), s.arch().regs[9]), (0, 0));
    }
}

#[test]
fn many_inputs_keep_history_bounded() {
    let mut s = Simulator::new(asm("b: j b"), SimConfig::default()).unwrap();
    for i in 0..5000 {
        s.with_soc(|soc| soc.set_buttons(i));
        s.step(1);
    }
    let back = s.view().can_step_back;
    assert!((100..=2000).contains(&back));
    assert_eq!(s.step_back(back), back);
    assert_eq!(s.arch().sys.soc.buttons(), (5000 - back as u32) & 0x3F);
}

#[test]
fn reset_restores_devices_but_not_physical_switches() {
    let mut s = Simulator::new(
        asm("li t0, 0x40030000\nli t1, 7\nsw t1, 0(t0)\nsw t1, 8(t0)"),
        SimConfig::default(),
    )
    .unwrap();
    s.with_soc(|soc| {
        soc.set_switches(0x81);
        soc.push_key(b'x');
    });
    s.run(100);
    assert_eq!(s.arch().sys.soc.leds(), 7);
    s.reset();
    let v = s.view().soc.devices;
    assert_eq!((v.leds, v.seven_seg, v.keys_pending), (0, 0, 0));
    assert_eq!(v.switches, 0x81);
}
