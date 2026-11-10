"""Мост cashcore: SshSession (cc-ssh через pyo3).

Контракт poll-модели: конструктор с known_hosts-путём, connect с
перебором паролей (RuntimeError с классификацией), execute -> dict,
стриминг событиями, disconnect/abort. Живые сетевые тесты — только
при CC4_LIVE_SSH (хост/пароль из окружения).
"""

from __future__ import annotations

import os

import pytest

from cashcontrol.core.native import cashcore

_SSH = getattr(cashcore, "SshSession", None)

requires_live = pytest.mark.skipif(
    not os.environ.get("CC4_LIVE_SSH"),
    reason="живой SSH-сервер не задан (CC4_LIVE_SSH)",
)


@pytest.fixture()
def tmp_kh(tmp_path):
    return str(tmp_path / "known_hosts")


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_constructor_defaults(tmp_kh):
    session = _SSH("203.0.113.1", tmp_kh)  # TEST-NET: без connect
    assert session.is_connected() is False
    assert "203.0.113.1" in repr(session)
    assert "password" not in repr(session).lower()


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_execute_before_connect_raises(tmp_kh):
    session = _SSH("203.0.113.1", tmp_kh)
    with pytest.raises(RuntimeError):
        session.execute("echo hi")


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_poll_empty_returns_none(tmp_kh):
    session = _SSH("203.0.113.1", tmp_kh)
    assert session.poll() is None


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_hostkey_handler_registrable(tmp_kh):
    calls: list[tuple] = []

    def dialog(decision, expected, algorithm, bits, fingerprint):
        calls.append((decision, algorithm, bits, fingerprint))
        return False, False

    session = _SSH("203.0.113.1", tmp_kh)
    session.set_hostkey_handler(dialog)
    assert len(calls) == 0  # колбэк зовётся только из handshake


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_disconnect_idempotent(tmp_kh):
    session = _SSH("203.0.113.1", tmp_kh)
    session.disconnect()
    session.disconnect()
    session.abort()
    assert session.is_connected() is False


@pytest.mark.skipif(_SSH is None, reason="мост не содержит SshSession")
def test_last_password_none_before_connect(tmp_kh):
    session = _SSH("203.0.113.1", tmp_kh)
    assert session.last_password is None


@requires_live
def test_live_connect_exec():
    host = os.environ["CC4_LIVE_SSH"]
    password = os.environ["CC4_LIVE_PASS"]
    kh = os.environ.get("CC4_LIVE_KH", os.path.join(os.environ["TEMP"], "cc4-live-kh"))
    session = _SSH(host, kh)
    got = session.connect([password])
    assert got == password
    assert session.is_connected() is True
    assert session.last_password == password
    try:
        result = session.execute("echo bridge-ok")
        assert result["success"] is True
        assert result["stdout"].strip() == "bridge-ok"
        sid = session.execute_streaming("echo line-a; echo line-b", 10)
        lines: list[str] = []
        ended = None
        for _ in range(200):
            event = session.poll()
            if event is None:
                continue
            if event["type"] == "stream_line" and event["id"] == sid:
                lines.append(event["line"])
            elif event["type"] == "stream_end" and event["id"] == sid:
                ended = event
                break
        assert lines == ["line-a", "line-b"]
        assert ended is not None and ended["exit_code"] == 0
    finally:
        session.disconnect()
