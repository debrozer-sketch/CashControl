//! Режимы терминала — порт pyte.modes.
//!
//! Приватные режимы в ядре хранятся сдвинутыми на 5 (как pyte:
//! `private=True` из Stream означает `mode << 5`).

pub const LNM: u32 = 20;
pub const IRM: u32 = 4;

pub const DECTCEM: u32 = 25 << 5;
pub const DECSCNM: u32 = 5 << 5;
pub const DECOM: u32 = 6 << 5;
pub const DECAWM: u32 = 7 << 5;
pub const DECCOLM: u32 = 3 << 5;

pub const DEFAULT_MODE: [u32; 2] = [DECAWM, DECTCEM];
