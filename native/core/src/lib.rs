//! Чистое ядро CashControl: без pyo3 и Qt. Публикует версию и модули.

pub mod vnc;

/// Версия ядра (общая с workspace).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
