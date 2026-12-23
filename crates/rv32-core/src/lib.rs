//! Motor de simulación RV32IM + Zicsr: sin red, sin E/S bloqueante y 100 % determinista.

pub mod assembler;
pub mod cache;
pub mod config;
pub mod disasm;
pub mod ecall;
pub mod elf;
pub mod examples;
pub mod isa;
pub mod machine;
pub mod memory;
pub mod metrics;
pub mod mmode;
pub mod pipeline;
pub mod predictor;
pub mod program;
pub mod simulator;
pub mod single_cycle;
pub mod snapshot;
pub mod soc;
