//! cc-db: DB-сессия ядра CashControl4 (tokio-postgres).
//!
//! Кусок 4: connect с перебором паролей (28P01 → следующая попытка),
//! таймауты с cancel-запросом (не дроп future — запрос гасится на
//! сервере через CancelRequest, соединение живёт), классификация
//! ошибок, конверсия строк в Python-совместимые значения.

pub mod decode;
pub mod session;

pub use decode::{cell_value, decode, decode_numeric};
pub use session::{CellValue, DbError, DbSession, QueryFull, QueryResult, SqlParams};
