"""Выбор транспорта для удалённой файловой системы (кусочек 8).

Транспорт — только ядро: kernel-SFTP там, где подсистема есть
(Ubuntu/openssh), иначе kernel-shell и kernel-SCP (dropbear/TinyCore).
SFTP-подсистемы нет у dropbear, TinyCore и вендорских сборок вроде касс
«Тиникор»: open_sftp отклоняется мгновенно (sftp_no_subsystem) или виснет
до sftp_timeout — на таких хостах работает только shell и SCP.
"""

from __future__ import annotations

import pytest

from cashcontrol.builtin.file_manager.backends import (
    SFTP_SUBSYSTEM_TIMEOUT,
    ScpShellBackend,
    build_remote_backend,
)
from cashcontrol.builtin.file_manager.kernel_transport import (
    KernelScpProvider,
    KernelShellRunner,
)


class _FakeKernelSession:
    """Двойник cashcore.SshSession: только то, что трогает выбор."""

    def __init__(self, sftp: object | None = "sftp", sftp_error: str | None = None):
        self._sftp = sftp
        self._sftp_error = sftp_error
        self.open_sftp_calls = 0
        self.host = "fake"

    def open_sftp(self):
        self.open_sftp_calls += 1
        if self._sftp_error:
            raise RuntimeError(self._sftp_error)
        if self._sftp is None:
            raise RuntimeError("sftp_no_subsystem: subsystem request failed")
        return self._sftp


@pytest.mark.asyncio
async def test_picks_kernel_sftp_when_subsystem_available():
    session = _FakeKernelSession()
    choice = await build_remote_backend(session)

    from cashcontrol.core.sftp import KernelSftpBackend

    assert isinstance(choice.backend, KernelSftpBackend)
    assert choice.used_sftp is True
    assert session.open_sftp_calls == 1


@pytest.mark.asyncio
async def test_no_subsystem_falls_back_to_kernel_shell_scp():
    session = _FakeKernelSession(sftp=None)
    choice = await build_remote_backend(session)

    assert isinstance(choice.backend, ScpShellBackend)
    assert isinstance(choice.backend._runner, KernelShellRunner)
    assert isinstance(choice.backend._scp, KernelScpProvider)
    assert choice.used_sftp is False
    assert choice.close_backend is False


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "error",
    [
        "sftp_no_subsystem: subsystem request failed",
        "sftp_timeout: no response",
    ],
    ids=["no-subsystem", "timeout"],
)
async def test_sftp_refusal_tags_fall_back_instead_of_raising(error):
    session = _FakeKernelSession(sftp_error=error)
    choice = await build_remote_backend(session)

    assert isinstance(choice.backend, ScpShellBackend)
    assert choice.used_sftp is False


@pytest.mark.asyncio
async def test_other_sftp_errors_are_not_swallowed():
    session = _FakeKernelSession(sftp_error="io_error: disk exploded")
    with pytest.raises(RuntimeError, match="disk exploded"):
        await build_remote_backend(session)


@pytest.mark.asyncio
async def test_no_session_is_an_error():
    with pytest.raises(RuntimeError, match="kernel"):
        await build_remote_backend(None)


@pytest.mark.asyncio
async def test_probe_runs_once_per_choice():
    session = _FakeKernelSession()
    await build_remote_backend(session)
    assert session.open_sftp_calls == 1


def test_default_sftp_timeout_is_finite():
    assert 0 < SFTP_SUBSYSTEM_TIMEOUT < 60
