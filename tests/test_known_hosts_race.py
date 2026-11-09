"""CC-08: гонка read-modify-write при записи known_hosts.

Было: волна автоподключения вкладок писала ключи без блокировки —
две параллельные сессии читали файл, каждая перезаписывала его целиком,
и ключ первой кассы терялся. Стало: threading.Lock + атомарная замена
через tmp-файл, межпроцессная блокировка best-effort.
"""

from __future__ import annotations

import builtins
import contextlib
import threading
from unittest.mock import patch

import pytest

from cashcontrol.core.ssh import SSHSession


@pytest.fixture
def kh_env(tmp_path, monkeypatch):
    """SSHSession с общим known_hosts во временном каталоге."""
    kh = tmp_path / "known_hosts"
    monkeypatch.setattr(SSHSession, "known_hosts_file", staticmethod(lambda: kh))
    monkeypatch.setattr(SSHSession, "_is_host_known", lambda self: True)
    monkeypatch.setattr(
        SSHSession, "_confirm_host_key", lambda self: None, raising=False)
    return kh


def _session(ip: str) -> SSHSession:
    sess = SSHSession.__new__(SSHSession)
    sess.host = ip
    sess.port = 22
    sess.login = "tc"
    sess.timeout = 5
    sess._conn = None
    sess._successful_password = None
    return sess


def _fake_conn(key_line: str):
    from types import SimpleNamespace

    key = SimpleNamespace(export_public_key=lambda: key_line.encode("ascii"))
    return SimpleNamespace(get_server_host_key=lambda: key)


def test_parallel_writes_keep_all_hosts(kh_env):
    """Восемь одновременных записей разных касс — все восемь в файле."""
    ips = [f"10.0.0.{i}" for i in range(1, 9)]
    barrier = threading.Barrier(8)

    def _record(ip: str) -> None:
        sess = _session(ip)
        sess._conn = _fake_conn(f"ssh-ed25519 AAAA{ip}")
        barrier.wait()  # одновременно
        sess._record_host_key()

    threads = [threading.Thread(target=_record, args=(ip,)) for ip in ips]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    content = kh_env.read_text(encoding="utf-8").splitlines()
    recorded = {line.split()[0] for line in content if line.strip()}
    assert recorded == set(ips), (
        f"потеряны записи касс: {set(ips) - recorded} — гонка read-modify-write")


def test_parallel_writes_same_host_single_entry(kh_env):
    """Повторная запись того же хоста не плодит строки."""
    barrier = threading.Barrier(4)

    def _record() -> None:
        sess = _session("10.0.0.7")
        sess._conn = _fake_conn("ssh-ed25519 AAAAsame")
        barrier.wait()
        sess._record_host_key()

    threads = [threading.Thread(target=_record) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    lines = [ln for ln in kh_env.read_text(encoding="utf-8").splitlines() if ln.strip()]
    assert len(lines) == 1, f"дубликаты записи: {lines}"


def test_replacement_preserves_other_entries(kh_env):
    kh_env.write_text(
        "10.0.0.1 ssh-ed25519 AAAAold1\n"
        "10.0.0.7 ssh-ed25519 AAAAold7\n",
        encoding="utf-8",
    )
    sess = _session("10.0.0.7")
    sess._conn = _fake_conn("ssh-ed25519 AAAAnew7")
    sess._record_host_key()

    content = kh_env.read_text(encoding="utf-8").splitlines()
    assert "10.0.0.1 ssh-ed25519 AAAAold1" in content
    assert "10.0.0.7 ssh-ed25519 AAAAnew7" in content
    assert not any("old7" in ln for ln in content)


def test_append_fallback_when_replace_fails(kh_env):
    """Отказ атомарной замены не теряет ключ — допись в конец."""
    kh_env.write_text("10.0.0.1 ssh-ed25519 AAAAold1\n", encoding="utf-8")

    real_replace = type(kh_env).replace

    def _failing_replace(self, target):
        raise OSError("disk full")

    sess = _session("10.0.0.7")
    sess._conn = _fake_conn("ssh-ed25519 AAAAnew7")
    with patch.object(type(kh_env), "replace", _failing_replace):
        sess._record_host_key()

    content = kh_env.read_text(encoding="utf-8")
    assert "10.0.0.1" in content, "прежние записи потеряны при fallback"
    assert "AAAAnew7" in content, "новый ключ потерян при fallback"
    del real_replace


def test_lock_failure_writes_nothing_and_reports_failure(kh_env, monkeypatch):
    """Незахваченная блокировка: файл не изменяется, ключ не «записан».

    И append, и read-modify-write при чужом lock теряли бы данные:
    append мог попасть в снапшот, который другой процесс вот-вот
    заменит, RMW — затереть его запись между нашим чтением и replace.
    Единственный безопасный исход — отказ без изменения файла.
    """
    from cashcontrol.core import ssh as ssh_mod

    kh_env.write_text(
        "10.0.0.9 ssh-ed25519 AAAAother-process\n",
        encoding="utf-8",
    )
    before = kh_env.read_text(encoding="utf-8")

    @contextlib.contextmanager
    def _lock_never_acquired(path):
        yield False  # другой процесс держит блокировку дольше deadline

    monkeypatch.setattr(ssh_mod, "_known_hosts_file_lock", _lock_never_acquired)

    sess = _session("10.0.0.7")
    sess._conn = _fake_conn("ssh-ed25519 AAAAnew7")
    assert sess._record_host_key() is False, (
        "отказ записи не должен сообщать об успешной регистрации")
    assert kh_env.read_text(encoding="utf-8") == before, (
        "файл изменён при незахваченной блокировке")


def test_lock_open_permission_error_reports_failure(kh_env, monkeypatch):
    """PermissionError на .lock: запись не выполняется, результат False."""

    kh_env.write_text("10.0.0.9 ssh-ed25519 AAAAother\n", encoding="utf-8")
    before = kh_env.read_text(encoding="utf-8")

    _real_open = builtins.open

    def _selective_open(f, *a, **kw):
        if str(f).endswith(".lock"):
            raise PermissionError("нет доступа к каталогу")
        return _real_open(f, *a, **kw)

    monkeypatch.setattr(builtins, "open", _selective_open)

    sess = _session("10.0.0.7")
    sess._conn = _fake_conn("ssh-ed25519 AAAAnew7")
    assert sess._record_host_key() is False
    assert kh_env.read_text(encoding="utf-8") == before


def test_lock_timeout_reports_failure(kh_env, monkeypatch):
    """Истёкший deadline захвата блокировки: отказ, файл не тронут."""
    from cashcontrol.core import ssh as ssh_mod

    kh_env.write_text("10.0.0.9 ssh-ed25519 AAAAother\n", encoding="utf-8")
    before = kh_env.read_text(encoding="utf-8")

    held = threading.Event()

    @contextlib.contextmanager
    def _lock_held_forever(path):
        # Имитация чужого процесса: lock не отдаётся до deadline
        yield False

    monkeypatch.setattr(ssh_mod, "_KH_LOCK_TIMEOUT", 0.05)
    monkeypatch.setattr(ssh_mod, "_known_hosts_file_lock", _lock_held_forever)

    sess = _session("10.0.0.7")
    sess._conn = _fake_conn("ssh-ed25519 AAAAnew7")
    assert sess._record_host_key() is False
    assert kh_env.read_text(encoding="utf-8") == before
    held.set()


def test_recording_succeeds_after_lock_released(kh_env, monkeypatch):
    """Сценарий A/B: B отказан при чужом lock; после освобождения повторная
    запись B успешна и не теряет запись A, сделанную между отказом и retry."""
    from cashcontrol.core import ssh as ssh_mod

    real_lock = ssh_mod._known_hosts_file_lock

    @contextlib.contextmanager
    def _lock_held_by_a(path):
        yield False  # A удерживает lock

    monkeypatch.setattr(ssh_mod, "_KH_LOCK_TIMEOUT", 0.05)
    monkeypatch.setattr(ssh_mod, "_known_hosts_file_lock", _lock_held_by_a)

    sess_b = _session("10.0.0.7")
    sess_b._conn = _fake_conn("ssh-ed25519 AAAAb7")
    assert sess_b._record_host_key() is False, "B записал при чужом lock"

    # A завершил replace и освободил lock: в файле появилась запись A
    kh_env.write_text("10.0.0.1 ssh-ed25519 AAAAa1\n", encoding="utf-8")

    # B повторяет запись — блокировка доступна
    monkeypatch.setattr(ssh_mod, "_known_hosts_file_lock", real_lock)
    assert sess_b._record_host_key() is True
    content = kh_env.read_text(encoding="utf-8")
    assert "10.0.0.1 ssh-ed25519 AAAAa1" in content, (
        "повторная запись B потеряла запись A")
    assert "10.0.0.7 ssh-ed25519 AAAAb7" in content
