//! Ядро VT100-эмулятора (порт pyte 0.8.2, кусочек 11).
//!
//! Stream — конечный автомат разбора escape-последовательностей;
//! Screen — модель экрана с буфером ячеек. Поведение построчно
//! повторяет pyte, паритет фиксируется golden-векторами.

mod charsets;
mod emulator;
mod graphics;
mod modes;
mod screen;
mod stream;
mod width;

pub use emulator::{EmuEvent, Emulator};
pub use screen::{Cell, Cursor, Screen};
pub use stream::{Event, Stream};
pub use width::char_width;
