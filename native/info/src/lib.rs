//! cc-info: чистые функции сборщиков информации над SSH-слоем ядра.
//!
//! Кусок 5: probe-батчинг os+cpu (один shell-скрипт вместо 8 exec)
//! и psql-чтение (guard read-only на уровне ядра). Без сети, без
//! async, без зависимостей — std only.

pub mod batch;
pub mod probe;
pub mod psql;

pub use probe::{parse, script};
