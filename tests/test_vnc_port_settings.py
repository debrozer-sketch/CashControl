"""Порт VNC один для всех потребителей, а не 5900 в двух местах.

Дефект, который закрывают эти проверки. Порт жил в двух независимых местах:
встроенный просмотр держал константу 5900 в своём конструкторе, а внешний
клиент и проверка готовности порта читали настройки. При нестандартном порте
встроенный просмотр уходил на 5900, внешний клиент — на настроенный, и
сервер поднимался на третьем значении. Результат: встроенная картинка молча
не появлялась, а «Подключить» рапортовал ошибкой.

Дополнительно проверяется, что перенос настроек VNC на вкладку «Программы»
не потерял ни одно поле.
"""

from __future__ import annotations

import asyncio

import pytest

pytest.importorskip("PySide6")

from cashcontrol.builtin.vnc import vnc_preview as vp

# ── порт берётся из настроек ────────────────────────────────────────


@pytest.fixture
def configured_port(monkeypatch, tmp_path):
    """Настройки с нестандартным портом."""
    from cashcontrol.infrastructure.config_manager import ConfigManager

    cfg = ConfigManager()
    monkeypatch.setattr(cfg.settings.connection, "vnc_port", 5911)
    monkeypatch.setattr(vp, "ConfigManager", lambda: cfg)
    return cfg


def test_port_defaults_to_settings_not_a_constant(configured_port):
    """Главная проверка: значение 5900 в конструкторе больше не зашито."""
    assert vp._configured_vnc_port() == 5911


def test_embedded_viewer_takes_the_configured_port(configured_port, qapp):
    widget = vp.EmbeddedVNCWidget("10.0.0.1")
    try:
        assert widget._port == 5911, "встроенный просмотр ушёл на старый порт"
    finally:
        widget.cleanup()


def test_explicit_port_overrides_settings(configured_port, qapp):
    """Явный аргумент остаётся явным — иначе тесты и VNC-окно нельзя было бы
    направить на другой порт."""
    widget = vp.EmbeddedVNCWidget("10.0.0.1", 5999)
    try:
        assert widget._port == 5999
    finally:
        widget.cleanup()


def test_broken_settings_fall_back_to_5900(monkeypatch, qapp):
    """Битый конфиг не должен ронять запуск просмотра."""
    class _Boom:
        @property
        def settings(self):
            raise RuntimeError("config unreadable")

    monkeypatch.setattr(vp, "ConfigManager", lambda: _Boom())
    assert vp._configured_vnc_port() == 5900


# ── команда запуска сервера ─────────────────────────────────────────


def test_start_command_uses_the_given_port():
    """Сервер должен подняться на том же порту, куда подключается просмотр."""
    assert "-rfbport 5911" in vp._x11vnc_cmd(5911)


def test_start_command_has_no_hardcoded_5900(configured_port):
    """Константа 5900 в команде означала бы сервер не на том порту."""
    cmd = vp._x11vnc_cmd(5911)
    assert "5900" not in cmd, f"в команде остался чужой порт: {cmd}"


# ── встроенный и внешний видят один порт ────────────────────────────


@pytest.mark.asyncio
async def test_external_client_gets_the_viewer_port(configured_port, monkeypatch,
                                                    tmp_path):
    """Внешний клиент и встроенный просмотр обязаны смотреть на один порт."""
    from cashcontrol.builtin.vnc.vnc_preview import VncPreviewWidget

    launched: list[list[str]] = []

    class _FakePopen:
        def __init__(self, args, **_kw):
            launched.append(list(args))

    monkeypatch.setattr(vp, "ConfigManager", lambda: configured_port)
    monkeypatch.setattr("subprocess.Popen", _FakePopen)
    monkeypatch.setattr(vp, "_VNC_START_DELAY", 0.0)
    monkeypatch.setattr(vp, "_SERVER_READY_TIMEOUT", 0.05)

    class _Result:
        success = True
        stdout = ""
        stderr = ""
        exit_code = 0

    class _Ssh:
        async def execute(self, command, **_kw):
            return _Result()

    class _Session:
        is_connected = True
        ssh = _Ssh()

    w = VncPreviewWidget("10.0.0.1")
    w._session = _Session()
    w._config = configured_port
    w._config.settings.programs.vnc_client_path = str(tmp_path / "v.exe")
    (tmp_path / "v.exe").write_bytes(b"x")

    try:
        w.open_client(fullscreen=True)
        for _ in range(80):
            await asyncio.sleep(0.02)

        assert launched, "внешний клиент не открылся"
        assert "10.0.0.1:5911" in launched[0], (
            f"клиент пошёл на другой порт: {launched[0]}"
        )
    finally:
        w.cleanup()


def test_client_window_inherits_the_port(configured_port, qapp):
    """Окно встроенного клиента создаётся с тем же портом, что и панель."""
    win = vp.VncClientWindow("10.0.0.1", port=5911)
    try:
        assert win.viewer._port == 5911
    finally:
        win.viewer.cleanup()
        win.deleteLater()


@pytest.mark.asyncio
async def test_port_check_looks_at_the_viewer_port(configured_port, qapp):
    """Проверка готовности порта смотрит туда же, куда подключается просмотр."""
    from cashcontrol.builtin.vnc.vnc_preview import VncPreviewWidget

    seen: list[str] = []

    class _Result:
        success = True
        stdout = ""
        stderr = ""
        exit_code = 0

    class _Ssh:
        async def execute(self, command, **_kw):
            seen.append(command)
            return _Result()

    class _Session:
        is_connected = True
        ssh = _Ssh()

    w = VncPreviewWidget("10.0.0.1")
    w._session = _Session()
    w._config = configured_port

    try:
        await w._port_listening()
        assert any(":5911 " in c for c in seen), f"порт в проверке другой: {seen}"
    finally:
        w.cleanup()


# ── настройки VNC перенесены на вкладку «Программы» ─────────────────


def test_programs_tab_owns_every_vnc_field(qapp):
    """Перенос не должен оставить поле без редактора."""
    from cashcontrol.gui.dialogs.settings.tab_programs import TabPrograms

    tab = TabPrograms()
    try:
        for name in ("vnc_port", "vnc_quality", "vnc_color_level",
                     "vnc_start_mode", "vnc_default_depth"):
            assert hasattr(tab, name), f"поле {name} потеряно при переносе"
    finally:
        tab.deleteLater()


def test_connection_tab_has_no_vnc_card(qapp):
    """На вкладке подключений карточки VNC быть не должно."""
    from cashcontrol.gui.dialogs.settings.tab_connection import TabConnection

    tab = TabConnection()
    try:
        for name in ("vnc_port", "vnc_quality", "vnc_color_level"):
            assert not hasattr(tab, name), f"поле {name} осталось в подключениях"
    finally:
        tab.deleteLater()


def test_programs_tab_saves_the_port(qapp):
    """Порт редактируется на «Программах» — значит и сохраняется оттуда."""
    from cashcontrol.gui.dialogs.settings.tab_programs import TabPrograms
    from cashcontrol.infrastructure.config_manager import ConfigManager

    tab = TabPrograms()
    cfg = ConfigManager()
    try:
        tab.load(cfg)
        tab.vnc_port.setText("5911")
        tab.save(cfg)
        assert int(cfg.settings.connection.vnc_port) == 5911
    finally:
        tab.deleteLater()


def test_programs_tab_saves_colour_level(qapp):
    """Глубина цвета переехала вместе с остальными настройками и не потеряна."""
    from cashcontrol.gui.dialogs.settings.tab_programs import TabPrograms
    from cashcontrol.infrastructure.config_manager import ConfigManager

    tab = TabPrograms()
    cfg = ConfigManager()
    try:
        tab.load(cfg)
        tab.vnc_color_level.setCurrentIndex(3)
        tab.save(cfg)
        assert cfg.settings.vnc_preview.color_level == "full"
    finally:
        tab.deleteLater()


def test_empty_port_falls_back_to_5900(qapp):
    """Пустое поле не должно писать в конфиг ноль или пустую строку."""
    from cashcontrol.gui.dialogs.settings.tab_programs import TabPrograms
    from cashcontrol.infrastructure.config_manager import ConfigManager

    tab = TabPrograms()
    cfg = ConfigManager()
    try:
        tab.load(cfg)
        tab.vnc_port.clear()
        tab.save(cfg)
        assert int(cfg.settings.connection.vnc_port) == 5900
    finally:
        tab.deleteLater()
