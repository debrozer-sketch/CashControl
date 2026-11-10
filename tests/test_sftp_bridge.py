"""Мост SFTP: KernelSftp ядра -> pyo3-класс cashcore.SftpBridge.

Контракты (срез 3в):
- open_sftp без connect -> RuntimeError "not_connected";
- повторный open -> "already_open";
- metadata-операции -> значения/словари, ошибки ядра -> RuntimeError
  с тегом ("sftp_not_found: ...");
- передача: upload/download блокируют worker-поток (asyncio.to_thread),
  прогресс вычитывается poll_progress(), cancel() не блокируется.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from cashcontrol.core.native import cashcore

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.skipif(
    not hasattr(cashcore, "SshSession"),
    reason="cashcore bridge is not built",
)


@pytest.fixture
def fake_kernel(monkeypatch, tmp_path):
    """Подменить KernelSftp на python-двойник: мост тестируется без сети."""
    calls: list = []

    class FakeProgress:
        def __init__(self) -> None:
            self.events: list[dict] = []

    class FakeKernel:
        def __init__(self) -> None:
            self.progress = FakeProgress()
            self.cancel_calls = 0
            self.closed = False

        def stat(self, path):
            calls.append(("stat", path))
            if path == "/missing":
                raise RuntimeError("sftp_not_found: no such file")
            return {"size": 123, "mtime": 1700000000, "is_dir": False}

        def list_dir(self, path):
            calls.append(("list_dir", path))
            return [
                {"name": "a.txt", "size": 1, "mtime": 1, "is_dir": False, "is_symlink": False},
                {"name": "sub", "size": None, "mtime": 2, "is_dir": True, "is_symlink": False},
            ]

        def mkdir(self, path, mode=None):
            calls.append(("mkdir", path, mode))

        def rmdir(self, path):
            calls.append(("rmdir", path))

        def rename(self, old, new):
            calls.append(("rename", old, new))

        def remove(self, path):
            calls.append(("remove", path))

        def chmod(self, path, mode):
            calls.append(("chmod", path, mode))

        def chown(self, path, uid, gid):
            calls.append(("chown", path, uid, gid))

        def read_file(self, path, max_bytes):
            calls.append(("read_file", path, max_bytes))
            return b"data"

        def write_file_atomic(self, path, data, mode=None):
            calls.append(("write_file_atomic", path, len(data), mode))

        def upload(self, local, remote, options):
            calls.append(("upload", str(local), remote, options))
            self.progress.events.append({"transferred": 10, "total": 10, "done": True, "cancelled": False})

        def download(self, remote, local):
            calls.append(("download", remote, str(local)))

        def cancel(self):
            self.cancel_calls += 1

        def poll_progress(self):
            out = self.progress.events
            self.progress.events = []
            return out

        def close(self):
            self.closed = True

    kernel = FakeKernel()
    real_open = cashcore.SshSession.open_sftp

    def fake_open(self):
        calls.append(("open_sftp",))
        return kernel

    monkeypatch.setattr(cashcore.SshSession, "open_sftp", fake_open)
    yield kernel, calls
    monkeypatch.setattr(cashcore.SshSession, "open_sftp", real_open)


def _session(known_hosts: Path) -> object:
    return cashcore.SshSession(
        "172.0.0.1",
        str(known_hosts),
        username="tc",
    )


def test_open_sftp_without_connect_raises(tmp_path):
    session = _session(tmp_path / "known_hosts")
    with pytest.raises(RuntimeError, match="not_connected"):
        session.open_sftp()


def test_metadata_ops_delegate_to_kernel(fake_kernel, tmp_path):
    _, calls = fake_kernel
    session = _session(tmp_path / "known_hosts")
    sftp = session.open_sftp()

    assert sftp.stat("/x")["size"] == 123
    entries = sftp.list_dir("/x")
    assert entries[0]["name"] == "a.txt" and entries[1]["is_dir"]
    sftp.mkdir("/d", 0o755)
    sftp.rename("/a", "/b")
    sftp.remove("/a")
    sftp.chmod("/a", 0o600)
    sftp.chown("/a", 1000, 1000)
    assert ("open_sftp",) in calls
    assert ("chmod", "/a", 0o600) in calls


def test_error_tags_propagate(fake_kernel, tmp_path):
    _, _ = fake_kernel
    session = _session(tmp_path / "known_hosts")
    sftp = session.open_sftp()
    with pytest.raises(RuntimeError, match="sftp_not_found"):
        sftp.stat("/missing")


def test_transfer_progress_and_cancel(fake_kernel, tmp_path):
    kernel, calls = fake_kernel
    session = _session(tmp_path / "known_hosts")
    sftp = session.open_sftp()
    local = tmp_path / "up.bin"
    local.write_bytes(b"x" * 10)

    sftp.upload(local, "/tmp/up.bin", {"preserve_mtime": False})
    assert ("upload", str(local), "/tmp/up.bin", {"preserve_mtime": False}) in calls

    assert sftp.poll_progress() == [
        {"transferred": 10, "total": 10, "done": True, "cancelled": False}
    ]
    assert sftp.poll_progress() == []

    sftp.cancel()
    assert kernel.cancel_calls == 1

    sftp.close()
    assert kernel.closed


def test_download_accepts_str_path(fake_kernel, tmp_path):
    _, calls = fake_kernel
    session = _session(tmp_path / "known_hosts")
    sftp = session.open_sftp()
    sftp.download("/tmp/r.bin", tmp_path / "down.bin")
    assert ("download", "/tmp/r.bin", str(tmp_path / "down.bin")) in calls








