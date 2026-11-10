"""Подтверждение доверия ключу хоста при первом контакте (TOFU).

Регрессия: ``SSHSession.connect`` в ветке first_contact писал ключ в
``data/known_hosts`` молча, и пароль уходил в ещё не подтверждённую
сессию. Теперь перед записью ключ спрашивается у async-обработчика
(``core.hostkey_confirm``); без обработчика — headless и тесты —
срабатывает graceful fallback: автодоверие с записью в аудит.
"""

from __future__ import annotations

import ast
from pathlib import Path

import pytest

from cashcontrol.core import hostkey_confirm
from cashcontrol.core.ssh import SSHSession

_SRC = Path("src/cashcontrol/core/ssh.py").read_text(encoding="utf-8")


class _FakeKey:
    """Минимальная имитация asyncssh-ключа для build_info."""

    def __init__(self, algorithm: str = "ssh-ed25519") -> None:
        self._algorithm = algorithm

    def get_algorithm(self) -> str:
        return self._algorithm

    def get_fingerprint(self, hash_name: str = "sha256") -> str:
        return f"{hash_name.upper()}:FAKEFP"


class _FakeConnectionSettings:
    def __init__(self, confirm: bool) -> None:
        self.ssh_confirm_first_key = confirm
        self.ssh_port = 22
        self.ssh_login = "tc"
        self.timeout = 10.0


class _FakeConnection:
    def __init__(self, confirm: bool) -> None:
        self.connection = _FakeConnectionSettings(confirm)


class _FakeConfig:
    def __init__(self, confirm: bool = True) -> None:
        self.settings = _FakeConnection(confirm)


@pytest.fixture(autouse=True)
def _clean_handler():
    """Реестр обработчиков глобальный — между тестами его надо чистить."""
    hostkey_confirm.set_handler(None)
    yield
    hostkey_confirm.set_handler(None)


@pytest.fixture
def session():
    return SSHSession("10.0.0.1", config=_FakeConfig())


async def test_confirm_true_records(session):
    handler_calls: list = []

    async def handler(info):
        handler_calls.append(info)
        return True

    hostkey_confirm.set_handler(handler)
    assert await session._confirm_first_key(_FakeKey()) is True
    assert len(handler_calls) == 1
    assert handler_calls[0].host == "10.0.0.1"
    assert handler_calls[0].algorithm == "ssh-ed25519"


async def test_confirm_false_denies(session):
    async def handler(info):
        return False

    hostkey_confirm.set_handler(handler)
    assert await session._confirm_first_key(_FakeKey()) is False


async def test_no_handler_headless_auto_trusts(session, caplog):
    """Graceful fallback: нет UI — ключ доверяется автоматически.

    Иначе headless-запуск и тесты не смогли бы подключиться вовсе.
    Решение не должно быть молчаливым — проверяем warning.
    """
    with caplog.at_level("WARNING"):
        assert await session._confirm_first_key(_FakeKey()) is True
    assert any("автоматически" in rec.message for rec in caplog.records)


async def test_setting_disabled_skips_handler():
    """Настройка off — прежнее поведение, до обработчика дело не доходит."""

    async def handler(info):
        raise AssertionError("обработчик не должен вызываться")

    hostkey_confirm.set_handler(handler)
    s = SSHSession("10.0.0.1", config=_FakeConfig(confirm=False))
    assert await s._confirm_first_key(_FakeKey()) is True


def test_build_info_ed25519_bits():
    import asyncssh

    key = asyncssh.generate_private_key("ssh-ed25519")
    info = hostkey_confirm.build_info(key, "10.0.0.9", 22)
    assert info.algorithm == "ssh-ed25519"
    assert info.bits == 256
    assert info.fingerprint.startswith("SHA256:")


def _connect_source() -> str:
    tree = ast.parse(_SRC)
    # Тело connect перенесено в _connect_locked (блокировка параллельных
    # подключений): порядок проверки ищем там
    sources = {
        node.name: ast.unparse(node)
        for node in ast.walk(tree)
        if isinstance(node, ast.AsyncFunctionDef)
        and node.name in ("connect", "_connect_locked")
    }
    if "_connect_locked" in sources:
        return sources["_connect_locked"]
    if "connect" in sources:
        return sources["connect"]
    raise AssertionError("SSHSession.connect не найден")


def test_confirm_gate_runs_before_recording():
    """Диалог доверия стоит до записи ключа — иначе вопрос бессмысленный."""
    src = _connect_source()
    assert src.index("_confirm_first_key") < src.index("_record_host_key")


def test_refusal_raises_host_key_rejected():
    """Отказ пользователя должен выходить отдельным исключением, а не
    проваливаться в общий перебор паролей: это решение, а не сетевая
    ошибка."""
    src = _connect_source()
    assert "HostKeyRejectedError" in src
