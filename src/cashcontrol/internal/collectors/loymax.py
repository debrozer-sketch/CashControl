"""
Loymax loyalty system collector.

Reads loymax.properties and extracts loymax.login value.

Файл может быть в кодировке Windows-1251 (cp1251). Собранный вручную psql
не нужен: транспорт SSH декодирует ответ как utf-8, а при неудаче как cp1251
(``core/ssh.py::_decode``), поэтому файл читается обычным ``cat`` и в hex
переводить незачем.

Applicable to: all cash types
"""

from __future__ import annotations

import re
from typing import TYPE_CHECKING

from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

PROPS_PATH = (
    "/home/tc/storage/crystal-cash/config/plugins/loymax.properties"
)

_ERROR_MAX_LEN = 200

_NO_SUCH_FILE = ("no such file", "not found", "нет такого файла")

# Пробелы здесь горизонтальные, а не \s. В \s входит перевод строки, и прежний
# шаблон «^\s*loymax\.login…» перескакивал с «loymax.login=» на строку ниже и
# тянул значение уже из «loymax.password=». На тестовом хосте проверено живьём:
# логин кассы приходил текстом комментария про пароль.
_H = r"[ \t]"
_LOGIN = re.compile(
    rf"(?m)^{_H}*loymax\.login{_H}*={_H}*([^\r\n]*?){_H}*\r?$"
)


def _read_failure(stderr: str, exit_code: int) -> str:
    """Причина, по которой файл не прочитан.

    Раньше любой отказ писался как «Файл loymax.properties не найден»: нет
    прав, оборвался SSH, на кассе другой путь — оператор видел одно и то же
    и шёл искать несуществующий файл. Текст cat (в нём есть и «No such file»,
    и «Permission denied») отличает эти случаи, поэтому в сообщение идёт он.
    """
    text = " ".join((stderr or "").split())
    lowered = text.lower()
    if any(mark in lowered for mark in _NO_SUCH_FILE):
        return f"Файл не найден: {PROPS_PATH}"
    if not text:
        return f"Файл {PROPS_PATH} не прочитан: код возврата {exit_code}"
    if len(text) > _ERROR_MAX_LEN:
        text = text[:_ERROR_MAX_LEN] + "…"
    return f"Файл {PROPS_PATH} не прочитан: {text}"


class LoymaxCollector:
    """Collects Loymax loyalty system login from loymax.properties."""

    async def collect(self, session: CashSession) -> dict[str, object]:
        """
        Collect Loymax login.

        Returns:
            Dict with:
                loymax_login:   e.g. "shop_001"
                loymax_error:   error message if not found / failed
        """
        info: dict[str, object] = {
            "loymax_login": None,
            "loymax_error": None,
        }

        if not session.ssh_connected:
            info["loymax_error"] = "SSH не подключён"
            return info

        try:
            result = await session.ssh.execute(f"cat '{PROPS_PATH}'")

            if result.exit_code != 0:
                info["loymax_error"] = _read_failure(
                    result.stderr, result.exit_code
                )
                logger.warning(
                    f"Loymax: {info['loymax_error']} on {session.host}, "
                    f"exit={result.exit_code}"
                )
                return info

            content = result.stdout

            # Файл прочитан — дальше отсутствие параметра означает, что его
            # действительно нет, а не что сбор не удался. Тексты различают эти
            # случаи, поэтому оператор не ищет несуществующий файл.
            match = _LOGIN.search(content)
            if match is None:
                info["loymax_error"] = (
                    "Файл прочитан, параметр loymax.login в нём отсутствует"
                )
            else:
                login = match.group(1).strip()
                if login:
                    info["loymax_login"] = login
                else:
                    info["loymax_error"] = (
                        "Файл прочитан, параметр loymax.login пустой"
                    )

        except Exception as e:
            info["loymax_error"] = f"Не удалось прочитать {PROPS_PATH}: {e}"
            logger.error(
                f"Failed to collect Loymax info from {session.host}: {e}"
            )

        return info
