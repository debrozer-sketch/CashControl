"""CashControl DB viewer: constants."""
from __future__ import annotations

_PAGE_SIZES = (50, 100, 200, 500, "Все")
_HISTORY_LIMIT = 100
_MAX_CONSOLE_ROWS = 500
# Потолок режима «Все»: QTableWidget держит по объекту на ячейку, 100 тыс.
# строк × 20 колонок — это миллионы QTableWidgetItem (сотни МБ и десятки
# секунд GUI-потока). Выше потолка грид показывает начало и пишет об
# усечении; экспорт CSV/JSON идёт отдельным воркером без этого лимита.
_MAX_TABLE_ROWS = 20_000

