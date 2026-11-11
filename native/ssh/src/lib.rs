//! cc-ssh: SSH-транспорт ядро CashControl4 (russh).
//!
//! Кусок 3а: known_hosts + TOFU + транспорт. Источник — прототип
//! (cashcontrol4-prototype.bundle, transport/ssh.rs), эталон
//! поведения — core/ssh.py из CashControl_3.

pub mod known_hosts;
pub mod pty;
pub mod pty_decoder;
pub mod scp;
pub mod session;
pub mod shell;
pub mod sftp;

pub use known_hosts::{HostKeyDecision, KnownHosts};
pub use pty::{PtyError, PtyEvent, PtySession};
pub use session::{
    AutoTrustGate, EventBus, ExecResult, GateVerdict, HostKeyGate, LineDecoder, SshError,
    SshEvent, SshSession,
};

