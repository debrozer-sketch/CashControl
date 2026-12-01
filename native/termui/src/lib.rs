//! cc-termui: рендер терминала в Slint (spike).
//!
//! Ядро — alacritty_terminal, транспорт — cc-ssh, рендер — свой
//! растеризатор на fontdue в SharedPixelBuffer.

pub mod font;
pub mod input;
pub mod kernel;
pub mod screen;
pub mod snippets;
pub mod window;

pub use window::{open_terminal_window, TermParams, TermStatus, TermWindow};

#[cfg(test)]
mod tests;
