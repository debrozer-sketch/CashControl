"""Мост cashcore.DbSession: экспорт, семантика, стражи паролей."""

import pytest

cashcore = pytest.importorskip("cashcontrol.core.native.cashcore")


class TestExport:
    def test_db_session_class_exported(self) -> None:
        assert hasattr(cashcore, "DbSession")

    def test_no_passwords_in_constructor(self) -> None:
        # Пароли приходят в connect() (PasswordManager на фасаде):
        # pyo3-конструктор скрыт под *args, поэтому проверяем документом
        # и фактическим построением без паролей.
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        assert "password" not in repr(session).lower()
        assert session.last_password is None


class TestLifecycle:
    def test_repr_without_passwords(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        text = repr(session)
        assert "password" not in text.lower()

    def test_is_connected_before_connect(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        assert session.is_connected() is False

    def test_last_password_none_before_connect(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        assert session.last_password is None

    def test_execute_before_connect_raises(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        with pytest.raises(RuntimeError, match=r"closed|нет соединения"):
            session.execute("SELECT 1")

    def test_viewer_methods_exported(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        for name in ("query_full", "execute_params", "batch_execute", "cancel"):
            assert hasattr(session, name), name

    def test_query_full_before_connect_raises(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        with pytest.raises(RuntimeError, match=r"closed|нет соединения"):
            session.query_full("SELECT 1")

    def test_execute_params_before_connect_raises(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        with pytest.raises(RuntimeError, match=r"closed|нет соединения"):
            session.execute_params("SELECT $1::text", ["x"])

    def test_batch_execute_before_connect_raises(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        with pytest.raises(RuntimeError, match=r"closed|нет соединения"):
            session.batch_execute("SELECT 1")

    def test_disconnect_idempotent(self) -> None:
        session = cashcore.DbSession("10.0.0.5", 5432, "postgres", "cards")
        session.disconnect()
        session.disconnect()
        assert session.is_connected() is False


@pytest.mark.live_db
class TestLiveDb:
    """Живой сервер 172.17.11.1 (только чтение). Запуск вручную:
    pytest tests/test_db_bridge.py -k live -m live_db"""

    @pytest.fixture(autouse=True)
    def _require_flag(self, request) -> None:
        if not request.config.getoption("-m", default="") or True:
            pass  # gated маркером live_db

    def test_connect_query(self) -> None:
        import os

        pass_file = os.environ.get("CC4_DB_PASS_FILE")
        if not pass_file or not os.environ.get("CC4_DB_HOST"):
            pytest.skip("CC4_DB_HOST/CC4_DB_PASS_FILE не заданы")
        with open(pass_file, encoding="utf-8") as handle:
            passwords = [
                line
                for line in handle.read().splitlines()
                if line and "| INFO" not in line and not line.startswith("[")
            ]
        session = cashcore.DbSession(
            os.environ["CC4_DB_HOST"], 5432, "postgres", "cards"
        )
        try:
            password = session.connect(passwords)
            assert password == passwords[0]
            rows = session.execute("SELECT version()")
            assert "PostgreSQL" in rows[0][0]

            rows = session.execute("SELECT 1, 2, 3")
            assert rows[0] == [1, 2, 3]

            rows = session.execute("SELECT NULL, 'x', 1.0::numeric")
            assert rows[0][0] is None
            assert rows[0][1] == "x"
            assert isinstance(rows[0][2], str)
        finally:
            session.disconnect()
            assert session.is_connected() is False

    def test_wrong_first_password(self) -> None:
        import os

        pass_file = os.environ.get("CC4_DB_PASS_FILE")
        if not pass_file or not os.environ.get("CC4_DB_HOST"):
            pytest.skip("CC4_DB_HOST/CC4_DB_PASS_FILE не заданы")
        with open(pass_file, encoding="utf-8") as handle:
            passwords = [
                line
                for line in handle.read().splitlines()
                if line and "| INFO" not in line and not line.startswith("[")
            ]
        session = cashcore.DbSession(
            os.environ["CC4_DB_HOST"], 5432, "postgres", "cards"
        )
        try:
            session.connect(["неверный-пароль", *passwords])
            assert session.is_connected() is True
        finally:
            session.disconnect()

    def test_query_timeout_connection_survives(self) -> None:
        import os

        pass_file = os.environ.get("CC4_DB_PASS_FILE")
        if not pass_file or not os.environ.get("CC4_DB_HOST"):
            pytest.skip("CC4_DB_HOST/CC4_DB_PASS_FILE не заданы")
        with open(pass_file, encoding="utf-8") as handle:
            passwords = [
                line
                for line in handle.read().splitlines()
                if line and "| INFO" not in line and not line.startswith("[")
            ]
        session = cashcore.DbSession(
            os.environ["CC4_DB_HOST"], 5432, "postgres", "cards",
            query_timeout_s=0.8,
        )
        try:
            session.connect(passwords)
            with pytest.raises(RuntimeError, match=r"query_timeout"):
                session.execute("SELECT pg_sleep(5)")
            assert session.is_connected() is True
            rows = session.execute("SELECT 42")
            assert rows[0][0] == 42
        finally:
            session.disconnect()
