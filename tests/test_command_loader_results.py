"""CC-05: TOML-команда сообщала об успехе после фактического отказа шага.

Было: handler не проверял result.success — systemctl restart с ошибкой
выглядел выполненным. Стало: ненулевой код возврата — отказ шага с
указанием кода, stderr и выполненных до него шагов; осознанно
допустимый провал помечается allow_failure в TOML.
"""

from __future__ import annotations

from types import SimpleNamespace

from cashcontrol.core.ssh import CommandResult
from cashcontrol.infrastructure.command_loader import CommandLoader


class _FakeSSH:
    """Скриптованный SSH: команда → (exit_code, stdout, stderr)."""

    def __init__(self, script: dict[str, tuple[int, str, str]] | None = None,
                 error: Exception | None = None) -> None:
        self.script = script or {}
        self.error = error
        self.calls: list[str] = []

    async def execute(self, command: str, timeout: int | None = None,
                      check: bool = False) -> CommandResult:
        self.calls.append(command)
        if self.error is not None:
            raise self.error
        code, out, err = self.script.get(command, (0, "", ""))
        return CommandResult(stdout=out, stderr=err,
                             exit_code=code, success=code == 0)


_TOML_TWO_STEPS = """
[command]
name = "two_steps"
description = "two steps"
category = "builtin"
timeout = 10

[[steps]]
label = "first"
command = "echo one"

[[steps]]
label = "second"
command = "echo two"
"""


def _load(tmp_path, toml_text: str):
    d = tmp_path / "commands"
    d.mkdir()
    (d / "cmd.toml").write_text(toml_text, encoding="utf-8")
    loader = CommandLoader(d)
    actions = loader.load_all()
    assert actions, "команда не загрузилась"
    return actions[0]


def test_single_successful_step(tmp_path):
    action = _load(tmp_path, _TOML_TWO_STEPS)
    session = SimpleNamespace(ssh=_FakeSSH())
    result = asyncio_run(action.handler(session))
    assert result["success"] is True


def test_failing_step_reports_failure(tmp_path):
    toml = _TOML_TWO_STEPS.replace("echo two", "false")
    action = _load(tmp_path, toml)
    session = SimpleNamespace(ssh=_FakeSSH(script={"false": (3, "", "boom")}))
    result = asyncio_run(action.handler(session))
    assert result["success"] is False, "ненулевой exit code не может быть успехом"
    assert "exit code 3" in result["message"]
    assert "boom" in result["details"]["errors"]
    assert result["details"]["completed_steps"] == ["first"], (
        "частичное выполнение многошаговой команды должно быть видно")


def test_transport_error_reports_failure(tmp_path):
    action = _load(tmp_path, _TOML_TWO_STEPS)
    session = SimpleNamespace(
        ssh=_FakeSSH(error=ConnectionError("link down")))
    result = asyncio_run(action.handler(session))
    assert result["success"] is False
    assert "link down" in result["details"]["errors"]


def test_allow_failure_step_keeps_success(tmp_path):
    """Осознанно допустимый ненулевой код — шаг проходит."""
    toml = _TOML_TWO_STEPS.replace(
        'command = "echo two"',
        'command = "false"\nallow_failure = true')
    action = _load(tmp_path, toml)
    session = SimpleNamespace(ssh=_FakeSSH())
    result = asyncio_run(action.handler(session))
    assert result["success"] is True


def test_first_step_failure_stops_remaining(tmp_path):
    toml = _TOML_TWO_STEPS.replace("echo one", "exit 7")
    action = _load(tmp_path, toml)
    ssh = _FakeSSH(script={"exit 7": (7, "", "denied")})
    session = SimpleNamespace(ssh=ssh)
    result = asyncio_run(action.handler(session))
    assert result["success"] is False
    assert "exit code 7" in result["message"]
    assert len(ssh.calls) == 1, "после провала шага остальные выполняться не должны"


def asyncio_run(coro):
    import asyncio
    return asyncio.run(coro)
