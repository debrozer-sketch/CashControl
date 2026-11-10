"""Повторный рендер секций информации о кассе.

Коллекторы собираются заново по кнопке «Обновить», но панель не должна
показывать прошлые значения. Раньше `InfoGroupWidget.add_items()` просто
дописывал поля в список, поэтому строка со старой ошибкой оставалась
навсегда: если на кассе не было `loymax.properties`, коллектор писал
«Файл не найден», и после добавления файла и обновления панель показывала
и ошибку, и новое значение одновременно.

Строки принадлежат секциям, поэтому виджет хранит их по имени секции и
заменяет целиком. Пустая секция обязана убирать свои строки, иначе они тоже
залипают.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")

from PySide6.QtWidgets import QWidget

from cashcontrol.core.info.info_manager import InfoField
from cashcontrol.gui.widgets.info_section_widget import InfoGroupWidget


@pytest.fixture
def group(qapp):
    w = InfoGroupWidget("Прочее")
    yield w
    w.deleteLater()


def _body(group: InfoGroupWidget) -> str:
    return group.findChild(type(group._body), "") or group._body


def test_first_render_shows_value(group):
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_001")])
    assert "shop_001" in group._body.text()


def test_error_is_replaced_by_value_on_refresh(group):
    """Сценарий пользователя: файла не было → добавили → обновили."""
    group.add_items(
        "loymax", [InfoField("loymax_error", "Loymax", "Файл не найден")]
    )
    assert "Файл не найден" in group._body.text()

    group.add_items(
        "loymax", [InfoField("loymax_login", "Loymax", "shop_001")]
    )

    text = group._body.text()
    assert "shop_001" in text, "новое значение должно появиться"
    assert "Файл не найден" not in text, "старое значение не должно оставаться"


def test_value_does_not_duplicate_on_repeated_refresh(group):
    for _ in range(3):
        group.add_items(
            "loymax", [InfoField("loymax_login", "Loymax", "shop_001")]
        )
    assert group._body.text().count("Loymax") == 1


def test_empty_section_removes_its_rows(group):
    group.add_items(
        "loymax", [InfoField("loymax_login", "Loymax", "shop_001")]
    )
    group.add_items("loymax", [])
    assert "Loymax" not in group._body.text()


def test_sections_of_one_group_do_not_overwrite_each_other(group):
    """В группе «Прочее» несколько секций, они должны сосуществовать."""
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_001")])
    group.add_items("qrid", [InfoField("qrid_login", "QRID", "terminal_7")])

    text = group._body.text()
    assert "shop_001" in text
    assert "terminal_7" in text


def test_rows_keep_first_render_order(group):
    group.add_items("first", [InfoField("a", "A", "1")])
    group.add_items("second", [InfoField("b", "B", "2")])
    group.add_items("first", [InfoField("a", "A", "3")])

    text = group._body.text()
    assert text.index("A") < text.index("B"), "порядок секций не должен прыгать"
    assert "3" in text and "1" not in text


def test_timeout_message_is_replaced_by_fields(group):
    """После отказа секция должна вернуться к обычному виду."""
    group.add_error("loymax", group.timeout_note("Касса не ответила за 10 с"))
    assert "не ответила" in group._body.text()

    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_001")])

    text = group._body.text()
    assert "не ответила" not in text, "текст отказа должен уйти"
    assert "shop_001" in text


def test_section_error_keeps_other_sections(group):
    """Корень дефекта: отказ одной секции стирал всю группу.

    На боевой кассе с пустым QRID DNS и Loymax приходили и отрисовывались
    первыми, после чего qrid отдавал ошибку и затирал их собой. Оператор
    видел только ошибку QRID и заключал, что DNS и Loymax не собираются,
    хотя обе секции приходили с данными.
    """
    group.add_items("dns", [InfoField("dns_servers", "DNS", "192.168.0.254")])
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "setd0185002")])
    group.add_error("qrid", "cashLinkQrId пустой")

    text = group._body.text()
    assert "192.168.0.254" in text, "DNS должен остаться видимым при отказе QRID"
    assert "setd0185002" in text, "Loymax должен остаться видимым при отказе QRID"
    assert "cashLinkQrId" in text, "сам отказ тоже должен быть на виден"


def test_section_error_before_other_sections(group):
    """Порядок прихода не должен влиять на итог: отказ приходит первым."""
    group.add_error("qrid", "cashLinkQrId пустой")
    group.add_items("dns", [InfoField("dns_servers", "DNS", "192.168.0.254")])
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "setd0185002")])

    text = group._body.text()
    assert "192.168.0.254" in text
    assert "setd0185002" in text
    assert "cashLinkQrId" in text


def test_timeout_keeps_other_sections(group):
    """Таймаут секции — такой же отказ секции, а не всей группы."""
    group.add_items("dns", [InfoField("dns_servers", "DNS", "192.168.0.254")])
    group.add_error("scales", group.timeout_note("Касса не ответила за 10 с"))

    text = group._body.text()
    assert "192.168.0.254" in text, "DNS должен остаться видимым при таймауте"
    assert "не ответила" in text


def test_alias_lookup_sees_refreshed_value(group):
    """Ссылка должна вести на текущее значение, а не на устаревшее."""
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_001")])
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_002")])

    flat = [f for fields in group._sections.values() for f in fields]
    assert [f.value for f in flat] == ["shop_002"]


# ── Смена темы ──────────────────────────────────────────────────────────
#
# Цвета задавались в конструкторе и больше не обновлялись: в тёмной теме
# текст панели оставался `#1a1a2e` на тёмном фоне и становился почти
# нечитаемым. Панель сведений — экран, на котором оператор читает значения.


def _body_color(widget):
    style = widget._body.styleSheet()
    return style.split("color: ")[1].split(";")[0] if "color: " in style else None


def test_info_group_recolors_on_theme_change(qapp):
    from cashcontrol.gui.theme_engine import ThemeEngine

    engine = ThemeEngine.instance()
    was = engine.current()
    group = InfoGroupWidget("Касса")
    group.add_items("loymax", [InfoField("loymax_login", "Loymax", "shop_001")])
    try:
        engine.apply("dark")
        dark = _body_color(group)
        engine.apply("light")
        light = _body_color(group)
    finally:
        engine.apply(was)

    assert dark is not None and light is not None
    assert dark != light, (
        "текст панели не переключается при смене темы: в тёмной он остаётся "
        "цветом светлой темы и становится нечитаемым"
    )


def test_problems_panel_recolors_on_theme_change(qapp):
    """У панели проблем строка собирается из цвета темы, её надо пересобрать."""
    from cashcontrol.gui.theme_engine import ThemeEngine
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    engine = ThemeEngine.instance()
    was = engine.current()
    panel = ProblemListWidget()
    panel.add_problem("Денежный ящик", "текст", "warning", "drawer_close")
    label = panel._rows[0][0]
    try:
        engine.apply("dark")
        dark = label.text()
        engine.apply("light")
        light = label.text()
    finally:
        engine.apply(was)

    assert dark != light, "подпись проблемы остаётся цвета прежней темы"


def test_skeleton_bars_recolor_on_theme_change(qapp):
    """Скелетоны рисуются цветом темы и тоже должны её переживать."""
    from PySide6.QtWidgets import QFrame

    from cashcontrol.gui.theme_engine import ThemeEngine
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget  # noqa: F401

    engine = ThemeEngine.instance()
    was = engine.current()
    group = InfoGroupWidget("Касса")
    assert group._skeleton is not None, "панель должна начинать со скелетона"
    bars = group._skeleton.findChildren(QFrame)
    assert bars, "скелетон должен содержать полосы"
    try:
        engine.apply("dark")
        dark = bars[0].styleSheet()
        engine.apply("light")
        light = bars[0].styleSheet()
    finally:
        engine.apply(was)

    assert dark != light, "полосы скелетона остались цвета прежней темы"


# ── Серьёзность проблемы ───────────────────────────────────────────────
#
# Параметр severity доходил до панели и молча выбрасывался: ошибка и
# предупреждение рисовались одинаковым CSS. У этих двух случаев разные
# действия оператора — «касса не отвечает» и «значение спорное».


def _tone(label) -> str:
    text = label.text()
    return text.split("color:")[1].split(";")[0].split('"')[0] if "color:" in text else ""


def test_error_and_warning_are_painted_differently(qapp):
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    panel = ProblemListWidget()
    panel.add_problem("DNS", "серверы имён не заданы", "error", "")
    panel.add_problem("Денежный ящик", "возможна ошибка", "warning", "drawer_close")

    tones = {_tone(row[0]) for row in panel._rows}
    assert len(tones) == 2, (
        f"ошибка и предупреждение нарисованы одним цветом ({tones}): оператор "
        "не отличит «касса не отвечает» от «значение спорное»"
    )


def test_severity_tone_matches_the_palette(qapp):
    """Тон берётся из палитры, а не из литерала: иначе не переживёт смену темы."""
    from cashcontrol.gui.theme_helper import color as _tc
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    panel = ProblemListWidget()
    panel.add_problem("DNS", "текст", "error", "")
    assert _tone(panel._rows[0][0]) == _tc("error")

    panel.add_problem("Банк", "текст", "warning", "")
    assert _tone(panel._rows[1][0]) == _tc("warning")


def test_unknown_severity_falls_back_to_secondary(qapp):
    """Неизвестная серьёзность не должна красить строку в цвет тревоги."""
    from cashcontrol.gui.theme_helper import color as _tc
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    panel = ProblemListWidget()
    panel.add_problem("Что-то", "текст", "что-то неожиданное", "")
    assert _tone(panel._rows[0][0]) == _tc("text_secondary")


def test_tone_survives_theme_switch(qapp):
    """Подпись проблемы пересобирается при смене темы, тон обязан меняться."""
    from cashcontrol.gui.theme_engine import ThemeEngine
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    engine = ThemeEngine.instance()
    was = engine.current()
    panel = ProblemListWidget()
    panel.add_problem("DNS", "текст", "error", "")
    label = panel._rows[0][0]
    try:
        engine.apply("dark")
        dark = _tone(label)
        engine.apply("light")
        light = _tone(label)
    finally:
        engine.apply(was)

    assert dark != light, "тон ошибки остался цветом прежней темы"


# ── Длинное значение не ломает панель ───────────────────────────────────
#
# Значение на кассе — путь к профилю, то есть слово без пробелов на 130+
# символов. Раньше такая строка раздувала панель до 1344 px: кнопка
# «Исправить» уезжала целиком за правый край, и на экране от неё не
# оставалось ничего.


def test_long_unbreakable_value_keeps_the_panel_width(qapp):
    from qfluentwidgets import PushButton

    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    long_path = "/home/tc/storage/crystal-cash/" + "d" * 100
    panel = ProblemListWidget()
    panel.add_problem("Денежный ящик", long_path, "warning", "drawer_close")
    panel.resize(400, 300)
    panel.show()
    qapp.processEvents()

    button = panel.findChildren(PushButton)[0]
    assert panel.width() <= 402, (
        f"панель раздулась длинным значением до {panel.width()} px при ширине 400"
    )
    assert button.x() + button.width() <= panel.width(), (
        "кнопка «Исправить» уехала за правый край и на экране её не видно"
    )
    panel.close()


def test_group_with_long_value_keeps_the_panel_width(qapp):
    long_path = "/home/tc/storage/crystal-cash/" + "d" * 100
    group = InfoGroupWidget("Касса")
    group.add_items("sw_path", [InfoField("sw_path", "Путь", long_path)])
    group.resize(400, 300)
    group.show()
    qapp.processEvents()

    assert group._body.width() <= 400, (
        f"подпись раздулась до {group._body.width()} px: панель перестала "
        "сжиматься вместе с окном"
    )
    group.close()


# ── Секции под возможности типа кассы ───────────────────────────────────
#
# На customer_display, keyboard и qrid стоял молчаливый `return`: секция
# исчезала, ничего не сообщая. Хуже всего, что если в группе больше ничего
# не пришло, группа навсегда оставалась со скелетоном — на экране висело
# «идёт сбор», который давно закончен.
#
# Тип кассы и секция приходят разными путями: если сбор cash_type упал, тип
# остаётся пустым, и «не применимо» становится утверждением о типе, которого
# у нас нет.


def _widget_with_group(cash_type, section):
    """Виджет с той группой, в которую секция попадает по карте секций.

    Раньше фикстура создавала только «Оборудование», и проверка qrid падала
    не из-за гейта, а потому что qrid живёт в «Прочем»: секция уходила в
    группу, которой у виджета не было.
    """
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.cash_session_widget import CashSessionWidget, _group_of

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = cash_type
    key = _group_of(section)
    group = InfoGroupWidget(key, widget)
    widget._group_widgets = {key: group}
    return widget, group


def _completed(name, data):
    from cashcontrol.core.info.info_manager import CollectionStatus, InfoSection

    return InfoSection(name, CollectionStatus.COMPLETE, data=dict(data))


# Данные под каждую секцию: сборщик кладёт свои ключи, и подстановка чужих
# дала бы пустую строку, которую тест принял бы за пропажу секции.
GATED = [
    ("customer_display", {"display_port": "COM3"}, "COM3"),
    ("keyboard", {"keyboard_model": "KeySonic"}, "KeySonic"),
    ("qrid", {"qrid": "AS1F000N7B2LKKKB"}, "AS1F000N7B2LKKKB"),
]


@pytest.mark.parametrize(("section", "data", "needle"), GATED)
def test_unknown_cash_type_shows_the_data(qapp, section, data, needle):
    """Тип не определён — данные правдивы, прятать их нельзя."""
    widget, group = _widget_with_group(None, section)
    widget._render_section(_completed(section, data))

    assert needle in group._body.text(), (
        f"{section}: при неопределённом типе кассы секция исчезла вместе с "
        "данными, хотя они собраны"
    )
    assert group._skeleton is None, (
        f"{section}: группа осталась со скелетоном — на экране висит «идёт "
        "сбор», который давно закончен"
    )


@pytest.mark.parametrize(("section", "data", "needle"), GATED)
def test_unsupported_cash_type_leaves_a_note(qapp, section, data, needle):
    """Тип известен и возможности нет — молчать нельзя, это не то же самое, что сбой."""
    widget, group = _widget_with_group("sco3", section)
    widget._render_section(_completed(section, data))

    text = group._body.text()
    assert "не поддерживается" in text, (
        f"{section}: для типа sco3 секция пропала без следа, и оператор не "
        "отличил бы «не поддерживается» от «касса не ответила»"
    )
    assert group._skeleton is None


@pytest.mark.parametrize(("section", "data", "needle"), GATED)
def test_supported_cash_type_renders_rows(qapp, section, data, needle):
    widget, group = _widget_with_group("pos", section)
    widget._render_section(_completed(section, data))

    assert needle in group._body.text()
    assert group._skeleton is None


# ── Устройства и справочник USB ─────────────────────────────────────────
#
# Коллектор добавляет поле только для порта, сопоставленного со справочником,
# а в список устройств кладёт каждый порт. Если один порт не сопоставлен,
# список длиннее полей, и прежний поиск по индексу отдавал устройству чужой
# alias_key: клик по первому переименовывал второе.


def _usb_alias(vid: str, pid: str) -> str:
    from cashcontrol.core.aliases.alias_manager import AliasManager

    return AliasManager.usb_key(vid, pid)


def _device_section(section_name, ports, matched_ports, fields_by_port):
    """Секция устройств: список по всем портам, поля — только по сопоставленным."""
    section = _completed(
        section_name,
        {
            section_name: [
                {"name": f"Устройство {p}", "port": p, "connected": True}
                for p in ports
            ]
        },
    )
    section.fields = [
        InfoField(
            key=f"{fields_by_port}_{p}",
            label="Устройство",
            value=f"Устройство {p}",
            alias_key=_usb_alias("1a86", "7523"),
        )
        for p in matched_ports
    ]
    return section


def test_unmatched_device_gets_no_alias(qapp):
    """Первый порт не сопоставлен — ссылка у него должна быть пустой."""
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = "pos"

    section = _device_section(
        "scanners", ["ttyUSB0", "ttyUSB1", "ttyUSB2"], ["ttyUSB1", "ttyUSB2"], "scanner"
    )
    items = widget._build_scanner_items(section)

    assert items[0].alias_key is None, (
        "несопоставленный порт получил чужую ссылку: переименование ушло бы "
        "на соседнее устройство"
    )
    assert items[1].alias_key == _usb_alias("1a86", "7523")
    assert items[2].alias_key == _usb_alias("1a86", "7523")


def test_alias_stays_with_its_own_device_when_the_first_is_matched(qapp):
    """Обратный случай: сопоставлен первый — второй не должен получить его ссылку."""
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = "pos"

    section = _device_section(
        "scanners", ["ttyUSB0", "ttyUSB1"], ["ttyUSB0"], "scanner"
    )
    items = widget._build_scanner_items(section)

    assert items[0].alias_key is not None
    assert items[1].alias_key is None


def test_all_devices_matched_get_their_own_alias(qapp):
    """Полный случай: ссылка у каждого устройства своя."""
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = "pos"

    section = _device_section(
        "scanners", ["ttyUSB0", "ttyUSB1"], ["ttyUSB0", "ttyUSB1"], "scanner"
    )
    items = widget._build_scanner_items(section)

    assert all(item.alias_key for item in items)


def test_scales_use_their_own_key_prefix(qapp):
    """У весов свой префикс поля: поиск по порту не должен искать `scanners_`."""
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = "pos"

    section = _device_section("scales", ["ttyUSB0"], ["ttyUSB0"], "scale")
    items = widget._build_scales_items(section)

    assert items[0].alias_key is not None, (
        "весы потеряли ссылку на справочник: префикс поля не совпал с тем, "
        "что ищет отрисовка"
    )
