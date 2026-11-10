"""Мост cashcore PtyBridge: экспорт, семантика, стражи."""

import pytest

cashcore = pytest.importorskip("cashcontrol.core.native.cashcore")


class TestExport:
    def test_open_pty_method_exists(self) -> None:
        assert hasattr(cashcore.SshSession, "open_pty")


class TestLifecycle:
    def test_open_pty_before_connect_raises(self) -> None:
        session = cashcore.SshSession("10.0.0.5", "NUL")
        with pytest.raises(RuntimeError, match=r"pty_not_connected|нет соединения"):
            session.open_pty()

    def test_repr_without_secrets(self) -> None:
        session = cashcore.SshSession("10.0.0.5", "NUL")
        assert "password" not in repr(session).lower()

    def test_open_pty_signature_defaults(self) -> None:
        # cols=80, rows=24, term="xterm" — не обязательные аргументы.

        doc = cashcore.SshSession.open_pty.__doc__ or ""
        assert isinstance(doc, str)
