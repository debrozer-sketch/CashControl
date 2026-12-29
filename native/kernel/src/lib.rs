#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

//! Чистое Sans-I/O ядро CashControl4: алгоритмы без сети, ФС и Win32.

pub mod hosts;
pub mod pg;
pub mod pty;
pub mod scp;
pub mod update;
pub mod vnc;
