"""Межпроцессная блокировка общих файлов (infrastructure.file_lock).

Контракт: True — блокировка взята; False — занято дольше дедлайна;
исключение тела ``with`` доходит до вызывающего неизменным. Регрессии:

* прежний генератор с вторым ``yield`` в ``except`` превращал исключение
  вызывающего в RuntimeError — тело with теряло настоящую ошибку;
* POSIX-ветка пробовала flock один раз и сразу отдавала False, хотя
  Windows-ветка ждала до дедлайна: на Linux параллельный процесс
  гарантированно терял запись.

Сценарий занятого лока проверяется вторым ПРОЦЕССОМ: msvcrt-блокировка
не действует на второй хендл того же процесса, поэтому потоками её не
эмулировать.
"""

from __future__ import annotations

import subprocess
import sys
import time
from pathlib import Path

import pytest

from cashcontrol.infrastructure import file_lock as file_lock_module
from cashcontrol.infrastructure.file_lock import file_lock

_HOLDER = """
import sys, time
from pathlib import Path
sys.path.insert(0, {repo!r})
from cashcontrol.infrastructure.file_lock import file_lock
with file_lock(Path({lock!r})) as locked:
    assert locked, "держатель должен захватить лок первым"
    print("HELD", flush=True)
    time.sleep({hold})
"""


def _start_holder(lock_path: Path, hold: float) -> subprocess.Popen:
    repo = str(Path(__file__).resolve().parent.parent)
    script = _HOLDER.format(repo=repo, lock=str(lock_path), hold=hold)
    return subprocess.Popen(
        [sys.executable, "-c", script],
        stdout=subprocess.PIPE,
        text=True,
    )


def _wait_held(proc: subprocess.Popen) -> None:
    assert proc.stdout is not None
    line = proc.stdout.readline()
    assert line.strip() == "HELD", f"держатель не захватил лок: {line!r}"


def test_lock_acquired_and_released(tmp_path):
    lock_path = tmp_path / "shared.lock"
    with file_lock(lock_path) as locked:
        assert locked is True
    # После выхода блокировка свободна: второй захват успешен.
    with file_lock(lock_path, timeout=0.2) as locked:
        assert locked is True


def test_body_exception_propagates_unchanged(tmp_path):
    lock_path = tmp_path / "shared.lock"

    class MyError(RuntimeError):
        pass

    with pytest.raises(MyError, match="настоящая ошибка"), file_lock(lock_path):
        raise MyError("настоящая ошибка")
    # И блокировка после этого свободна.
    with file_lock(lock_path, timeout=0.2) as locked:
        assert locked is True


def test_busy_lock_yields_false_after_deadline(tmp_path):
    """Занятый другим процессом лок не ждёт вечно и честно сообщает об отказе."""
    lock_path = tmp_path / "shared.lock"
    proc = _start_holder(lock_path, hold=3.0)
    try:
        _wait_held(proc)
        with file_lock(lock_path, timeout=0.1) as locked:
            assert locked is False
    finally:
        proc.kill()
        proc.wait(timeout=5)


def test_retry_waits_until_other_process_releases(tmp_path):
    """Захват ждёт освобождения другим процессом, а не сдаётся сразу.

    Прежний POSIX-путь пробовал flock один раз: короткая удержка второго
    процесса приводила к отказу и потере записи. Windows всегда ждала;
    здесь фиксируется единое поведение.
    """
    lock_path = tmp_path / "shared.lock"
    proc = _start_holder(lock_path, hold=0.5)
    try:
        _wait_held(proc)
        t0 = time.monotonic()
        with file_lock(lock_path, timeout=5.0) as locked:
            assert locked is True
        # Дождались именно освобождения, а не отказались сразу.
        assert time.monotonic() - t0 >= 0.2
    finally:
        proc.kill()
        proc.wait(timeout=5)


def test_timeout_attribute_is_module_level(tmp_path):
    """Дедлайн берётся из атрибута модуля — тесты его подменяют."""
    assert hasattr(file_lock_module, "LOCK_TIMEOUT")
