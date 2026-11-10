"""Секции os/cpu: один probe-execute через ядро, отказоустойчивость."""

from __future__ import annotations

from types import SimpleNamespace
from typing import Any

from cashcontrol.core.info.collectors.cpu_info import CPUInfoCollector
from cashcontrol.core.info.collectors.os_info import OSInfoCollector

PROBE_OUTPUT = (
    "KERNEL=4.14.10-tinycore\n"
    "ARCHITECTURE=i686\n"
    "HOSTNAME=register-01\n"
    "OS_TYPE=tinycore\n"
    "OS_VERSION=10.1\n"
    "CPU_MODEL=Intel(R) Celeron(R) CPU J1900\n"
    "CPU_CORES=4\n"
)


class _FakeSSH:
    def __init__(self, *, fail: bool = False) -> None:
        self.commands: list[str] = []
        self.fail = fail
        self.is_closing = False

    async def execute(self, command: str, **_kw) -> Any:
        self.commands.append(command)
        if self.fail:
            raise RuntimeError("transport: connection dropped")
        return SimpleNamespace(success=True, stdout=PROBE_OUTPUT, stderr="")


def _session(ssh: _FakeSSH) -> SimpleNamespace:
    return SimpleNamespace(
        host="10.0.0.5",
        ssh=ssh,
        os_type=None,
        os_version=None,
        hostname=None,
        closing=False,
    )


class TestOSInfo:
    async def test_single_execute_full_fields(self) -> None:
        ssh = _FakeSSH()
        info = await OSInfoCollector().collect(_session(ssh))

        assert len(ssh.commands) == 1, (
            f"exec: {len(ssh.commands)} — probe-батч должен дать один вызов"
        )
        assert "uname -r" in ssh.commands[0]
        assert info == {
            "os_type": "tinycore",
            "os_version": "10.1",
            "kernel": "4.14.10-tinycore",
            "hostname": "register-01",
            "architecture": "i686",
        }

    async def test_session_fields_updated(self) -> None:
        session = _session(_FakeSSH())
        await OSInfoCollector().collect(session)
        assert session.os_type == "tinycore"
        assert session.os_version == "10.1"
        assert session.hostname == "register-01"

    async def test_execute_failure_gives_all_none(self) -> None:
        ssh = _FakeSSH(fail=True)
        info = await OSInfoCollector().collect(_session(ssh))
        assert info == {
            "os_type": None,
            "os_version": None,
            "kernel": None,
            "hostname": None,
            "architecture": None,
        }

    async def test_unsuccessful_result_gives_all_none(self) -> None:
        ssh = _FakeSSH()

        async def _fail(*_a, **_kw) -> Any:
            return _result(success=False, stderr="boom")

        ssh.execute = _fail  # type: ignore[method-assign]
        info = await OSInfoCollector().collect(_session(ssh))
        assert info["os_type"] is None


def _result(*, success: bool, stdout: str = "", stderr: str = "") -> Any:
    return SimpleNamespace(success=success, stdout=stdout, stderr=stderr)


class TestCPUInfo:
    async def test_single_execute_cpu_fields(self) -> None:
        ssh = _FakeSSH()
        info = await CPUInfoCollector().collect(_session(ssh))
        assert len(ssh.commands) == 1
        assert info == {
            "cpu_model": "Intel(R) Celeron(R) CPU J1900",
            "cpu_cores": "4",
        }

    async def test_execute_failure_gives_all_none(self) -> None:
        ssh = _FakeSSH(fail=True)
        info = await CPUInfoCollector().collect(_session(ssh))
        assert info == {"cpu_model": None, "cpu_cores": None}
