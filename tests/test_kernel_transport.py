"""Kernel-транспорт file_manager (кусочек 8): shell/SCP адаптеры.

Экранирование путей SCP переехало в ядро (native/ssh/tests/scp_tests.rs,
shlex-паритет проверен там же, включая «ambiguous target» на TinyCore).
Здесь — контракт питоновской стороны: shell_run → ShellResult, scp-вызовы
в to_thread с теми же аргументами, transfer_section сериализует перенос
против shell-команд на одной сессии.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.builtin.file_manager.kernel_transport import (
    KernelScpProvider,
    KernelShellRunner,
)


class _FakeKernelSession:
    def __init__(self):
        self.shell_calls: list[tuple] = []
        self.scp_calls: list[tuple] = []

    def shell_run(self, command, timeout_s=None):
        self.shell_calls.append((command, timeout_s))
        return {"exit_code": 0, "stdout": "ok\n", "stderr": ""}

    def scp_upload(self, local, remote, preserve):
        self.scp_calls.append(("upload", local, remote, preserve))

    def scp_download(self, remote, local, preserve):
        self.scp_calls.append(("download", remote, local, preserve))


@pytest.mark.asyncio
async def test_runner_maps_shell_run_to_shell_result():
    session = _FakeKernelSession()
    runner = KernelShellRunner(session, timeout=7.0)

    result = await runner.run("ls /")

    assert result.stdout == b"ok\n"
    assert result.stderr == b""
    assert result.exit_code == 0
    assert result.ok
    assert session.shell_calls == [("ls /", 7.0)]


@pytest.mark.asyncio
async def test_runner_timeout_defaults_and_overrides():
    session = _FakeKernelSession()
    runner = KernelShellRunner(session, timeout=15.0)

    await runner.run("a")
    await runner.run("b", timeout=3.0)

    assert [t for _, t in session.shell_calls] == [15.0, 3.0]


@pytest.mark.asyncio
async def test_provider_passes_transfer_args():
    session = _FakeKernelSession()
    provider = KernelScpProvider(session)

    await provider.upload("/local/file.bin", "/tmp/a b.txt", preserve=False)
    await provider.download("/tmp/back.txt", "/local/back.bin")

    assert session.scp_calls == [
        ("upload", "/local/file.bin", "/tmp/a b.txt", False),
        ("download", "/tmp/back.txt", "/local/back.bin", True),
    ]


@pytest.mark.asyncio
async def test_transfer_section_serializes_scp_against_shell():
    """Пока держат transfer_section, shell-команда ждёт лок (паритет _3:
    dropbear мешает протокол, если shell и scp идут одновременно)."""
    session = _FakeKernelSession()
    runner = KernelShellRunner(session)
    order: list[str] = []

    async def _scp_inside_section():
        async with runner.transfer_section():
            order.append("section:start")
            await asyncio.sleep(0.01)
            order.append("section:end")

    async def _shell_after_section_start():
        await asyncio.sleep(0.002)
        await runner.run("echo x")
        order.append("shell")

    await asyncio.gather(_scp_inside_section(), _shell_after_section_start())

    assert order.index("section:end") < order.index("shell"), (
        "shell-команда не должна исполняться внутри transfer_section"
    )
