//! cc-ssh: SSH-транспорт ядро CashControl4 (russh).
//!
//! Кусок 3а: known_hosts + TOFU + транспорт. Источник — прототип
//! (cashcontrol4-prototype.bundle, transport/ssh.rs), эталон
//! поведения — core/ssh.py из CashControl_3.

pub mod known_hosts;

pub use known_hosts::{HostKeyDecision, KnownHosts};
