"""Programs settings tab — external tool paths and built-in software options."""

from __future__ import annotations

import platform
from pathlib import Path
from typing import TYPE_CHECKING

from PySide6.QtCore import Qt
from PySide6.QtGui import QIntValidator
from PySide6.QtWidgets import (
    QFileDialog,
    QHBoxLayout,
    QScrollArea,
    QSizePolicy,
    QVBoxLayout,
    QWidget,
)
from qfluentwidgets import (
    BodyLabel,
    CardWidget,
    ComboBox,
    FluentIcon,
    LineEdit,
    SubtitleLabel,
    ToolButton,
)

from cashcontrol.gui.theme_helper import _label_minimum, font_size, label_width
from cashcontrol.gui.theme_helper import color as _tc

if TYPE_CHECKING:
    from cashcontrol.infrastructure.config_manager import ConfigManager

_IS_LINUX = platform.system() == "Linux"

# Минимум ширины колонки подписей, а не фиксированная ширина.
# Фиксированная режет текст: «Глубина цвета» не помещалась в 120,
# «Кеш информации (сек):» — даже в 220. Колонка растёт под содержимое
# и ничего не обрезает.
_LABEL_W = label_width("settings")
_BTN_SIZE = 32
_ARG_W = 250

_LINUX_SSH_CLIENTS = [
    ("ssh (OpenSSH, по умолчанию)", "ssh"),
    ("kitty", "kitty"),
    ("gnome-terminal", "gnome-terminal"),
    ("konsole", "konsole"),
    ("xterm", "xterm"),
    ("alacritty", "alacritty"),
    ("foot (Wayland)", "foot"),
    ("mate-terminal", "mate-terminal"),
    ("custom...", ""),
]

_LINUX_VNC_CLIENTS = [
    ("remmina", "remmina"),
    ("xtightvncviewer", "xtightvncviewer"),
    ("tightvnc", "tightvnc"),
    ("rdesktop", "rdesktop"),
    ("xfreerdp", "xfreerdp"),
    ("custom...", ""),
]

# Аргументы редактируются только там, где они реально используются.
# Шаблоны SSH/VNC/WinSCP были местом силы: запуск шел собственными
# сборщиками команд (toolbar), шаблоны никогда не читались.
_EXTERNAL_DEFAULTS = {
    "db_args_template": "-h {host} -p {db_port} -U {db_login}",
}


class TabPrograms(QWidget):
    """External program paths and built-in software options."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self._setup_ui()

    def _setup_ui(self) -> None:
        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)

        scroll = QScrollArea(self)
        scroll.setWidgetResizable(True)
        scroll.setFrameShape(scroll.Shape.NoFrame)
        scroll.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Expanding)

        inner = QWidget()
        inner_layout = QVBoxLayout(inner)
        inner_layout.setContentsMargins(4, 4, 8, 4)
        inner_layout.setSpacing(8)

        inner_layout.addWidget(self._make_external_card())
        inner_layout.addWidget(self._make_builtin_card())
        inner_layout.addStretch()
        scroll.setWidget(inner)
        root.addWidget(scroll, stretch=1)

    def _make_external_card(self) -> CardWidget:
        card = CardWidget(self)
        card.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        layout = QVBoxLayout(card)
        layout.setContentsMargins(14, 10, 14, 12)
        layout.setSpacing(4)
        layout.addWidget(SubtitleLabel("Внешние программы", card))

        programs = [
            ("SSH-клиент", "ssh_client_path", None),
            ("VNC-клиент", "vnc_client_path", None),
            ("WinSCP", "winscp_path", None),
            ("PostgreSQL", "db_client_path", "db_args_template"),
        ]
        for name, path_key, args_key in programs:
            self._program_row(layout, card, name, path_key, args_key)

        if _IS_LINUX:
            hint = BodyLabel(
                "На Linux программы — системные пакеты (apt install). "
                "Если путь не задан — используется встроенный инструмент.",
                card,
            )
        else:
            hint = BodyLabel(
                "Переменные аргументов: {host} {port} {login} {display} {db_port} {db_login}. "
                "Если путь не задан или файл не найден — используется встроенный инструмент.",
                card,
            )
        hint.setWordWrap(True)
        hint.setStyleSheet(f"color: {_tc('text_secondary')}; font-size: {font_size('hint')}px;")
        layout.addWidget(hint)
        return card

    def _program_row(self, layout: QVBoxLayout, parent: QWidget,
                     name: str, path_key: str,
                     args_key: str | None) -> None:
        row = QHBoxLayout()
        row.setSpacing(6)

        name_lbl = BodyLabel(name, parent)
        name_lbl.setMinimumWidth(_LABEL_W)
        name_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)

        if _IS_LINUX and path_key in ("ssh_client_path", "vnc_client_path"):
            # Linux: dropdown с терминалами (QComboBox из-за бага qfluentwidgets)
            from PySide6.QtWidgets import QComboBox
            combo = QComboBox(parent)
            if path_key == "ssh_client_path":
                for text, _ in _LINUX_SSH_CLIENTS:
                    combo.addItem(text)
            else:
                for text, _ in _LINUX_VNC_CLIENTS:
                    combo.addItem(text)
            combo.setFixedWidth(200)
            combo.setToolTip("Встроенный терминал или SSH-клиент" if path_key == "ssh_client_path" else "Встроенный VNC-клиент или внешний")
            combo.currentTextChanged.connect(
                lambda txt, k=path_key: None  # placeholder
            )
            setattr(self, path_key, combo)
            widget = combo
        else:
            path_edit = LineEdit(parent)
            path_edit.setPlaceholderText("Путь к программе…")
            path_edit.setClearButtonEnabled(True)
            path_edit.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
            setattr(self, path_key, path_edit)
            widget = path_edit

        if not _IS_LINUX:
            browse_btn = ToolButton(FluentIcon.FOLDER, parent)
            browse_btn.setFixedSize(_BTN_SIZE, _BTN_SIZE)
            browse_btn.setToolTip("Выбрать файл")
            browse_btn.clicked.connect(
                lambda _checked=False, e=widget: self._browse_file(e)
            )

        row.addWidget(name_lbl)
        row.addWidget(widget, stretch=1)
        if not _IS_LINUX:
            row.addWidget(browse_btn)
        if args_key is not None:
            args_edit = LineEdit(parent)
            args_edit.setFixedWidth(_ARG_W)
            args_edit.setPlaceholderText(_EXTERNAL_DEFAULTS[args_key])
            args_edit.setClearButtonEnabled(True)
            args_edit.setToolTip("Аргументы запуска (см. описание ниже)")
            row.addWidget(args_edit)
            setattr(self, args_key, args_edit)
        layout.addLayout(row)

    def _on_linux_combo_changed(self, text: str, path_key: str) -> None:
        """Handle Linux dropdown selection — set executable name."""
        if "custom" in text.lower():
            setattr(self, path_key, LineEdit(self))
            setattr(self, path_key, getattr(self, path_key))

    def _make_builtin_card(self) -> CardWidget:
        card = CardWidget(self)
        card.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        layout = QVBoxLayout(card)
        layout.setContentsMargins(14, 10, 14, 12)
        layout.setSpacing(6)
        layout.addWidget(SubtitleLabel("Встроенное ПО", card))

        layout.addWidget(self._section_label(card, "Файловый менеджер"))
        fm_row = QHBoxLayout()
        fm_row.setSpacing(6)
        fm_lbl = BodyLabel("Каталог на кассе:", card)
        fm_lbl.setMinimumWidth(_LABEL_W)
        fm_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.file_manager_start_dir = LineEdit(card)
        self.file_manager_start_dir.setPlaceholderText("/home/tc/storage")
        self.file_manager_start_dir.setClearButtonEnabled(True)
        self.file_manager_start_dir.setSizePolicy(
            QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed
        )
        fm_row.addWidget(fm_lbl)
        fm_row.addWidget(self.file_manager_start_dir, stretch=1)
        layout.addLayout(fm_row)

        # VNC-настройки живут здесь, а не на вкладке подключений: это
        # параметры просмотра и внешнего клиента, а не канала к кассе.
        # Порт VNC тоже здесь по той же причине — он относится к тому, как
        # мы смотрим на кассу, а список подключений о нём не знает.
        layout.addWidget(self._section_label(card, "VNC-просмотр"))
        vnc_row = QHBoxLayout()
        vnc_row.setSpacing(6)
        mode_lbl = BodyLabel("Режим открытия:", card)
        mode_lbl.setMinimumWidth(_label_minimum(mode_lbl, _LABEL_W))
        mode_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.vnc_start_mode = ComboBox(card)
        self.vnc_start_mode.addItems(["Окно", "Полный экран"])
        self.vnc_start_mode.setFixedWidth(150)
        vnc_row.addWidget(mode_lbl)
        vnc_row.addWidget(self.vnc_start_mode)
        vnc_row.addSpacing(8)
        depth_lbl = BodyLabel("Глубина цвета:", card)
        depth_lbl.setMinimumWidth(_label_minimum(depth_lbl, _LABEL_W))
        depth_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.vnc_default_depth = ComboBox(card)
        self.vnc_default_depth.addItems(["8 бит", "16 бит", "32 бита"])
        self.vnc_default_depth.setFixedWidth(120)
        vnc_row.addWidget(depth_lbl)
        vnc_row.addWidget(self.vnc_default_depth)
        vnc_row.addStretch()
        layout.addLayout(vnc_row)

        port_row = QHBoxLayout()
        port_row.setSpacing(6)
        port_lbl = BodyLabel("Порт VNC:", card)
        port_lbl.setMinimumWidth(_label_minimum(port_lbl, _LABEL_W))
        port_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.vnc_port = LineEdit(card)
        self.vnc_port.setPlaceholderText("5900")
        self.vnc_port.setClearButtonEnabled(True)
        self.vnc_port.setFixedWidth(90)
        self.vnc_port.setValidator(QIntValidator(1, 65535))
        port_row.addWidget(port_lbl)
        port_row.addWidget(self.vnc_port)
        port_row.addSpacing(8)
        qual_lbl = BodyLabel("Качество:", card)
        qual_lbl.setMinimumWidth(_label_minimum(qual_lbl, _LABEL_W))
        qual_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.vnc_quality = ComboBox(card)
        self.vnc_quality.addItems(["Auto", "High", "Medium", "Low", "Custom"])
        self.vnc_quality.setMinimumWidth(140)
        port_row.addWidget(qual_lbl)
        port_row.addWidget(self.vnc_quality)
        port_row.addSpacing(8)
        level_lbl = BodyLabel("Палитра клиента:", card)
        level_lbl.setMinimumWidth(_label_minimum(level_lbl, _LABEL_W))
        level_lbl.setAlignment(Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight)
        self.vnc_color_level = ComboBox(card)
        self.vnc_color_level.addItems(
            ["rgb111 — 8 цветов", "rgb222 — 64 цвета",
             "pal8 — 256 цветов", "full — True Color"]
        )
        self.vnc_color_level.setMinimumWidth(200)
        port_row.addWidget(level_lbl)
        port_row.addWidget(self.vnc_color_level)
        port_row.addStretch()
        layout.addLayout(port_row)

        vnc_hint = BodyLabel(
            "Порт и качество применяются при следующем подключении VNC. "
            "Путь к внешнему клиенту — выше, в разделе «Внешние программы».",
            card,
        )
        vnc_hint.setStyleSheet(
            f"color: {_tc('text_secondary')}; font-size: {font_size('hint')}px;")
        vnc_hint.setWordWrap(True)
        layout.addWidget(vnc_hint)

        term_label = self._section_label(card, "SSH-терминал")
        layout.addWidget(term_label)
        hotkeys = BodyLabel(
            "Горячие клавиши: Ctrl+N — новое подключение, Ctrl+W — закрыть вкладку, "
            "Ctrl+Tab — переключение вкладок, Ctrl+Space — выбрать сниппет, "
            "Ctrl++ / Ctrl+- — размер шрифта, Ctrl+0 — сброс, Ctrl+Shift+C/V — копировать/вставить, "
            "Shift+PgUp / Shift+PgDn — прокрутка.",
            card,
        )
        hotkeys.setWordWrap(True)
        hotkeys.setStyleSheet(f"color: {_tc('text_secondary')}; font-size: {font_size('hint')}px;")
        layout.addWidget(hotkeys)
        return card

    def _set_vnc_color_level(self, val: str) -> None:
        """Глубина цвета приходит из настроек коротким ключом.

        В комбинаторе варианты подписаны по-человечески («rgb222 — 64 цвета»),
        поэтому индекс считается по таблице, а не ищется текстом.
        """
        mapping = {"rgb111": 0, "rgb222": 1, "pal8": 2, "full": 3}
        idx = mapping.get(val, 1)
        if 0 <= idx < self.vnc_color_level.count():
            self.vnc_color_level.setCurrentIndex(idx)

    def _get_vnc_color_level(self) -> str:
        mapping = {0: "rgb111", 1: "rgb222", 2: "pal8", 3: "full"}
        return mapping.get(self.vnc_color_level.currentIndex(), "rgb222")

    def _section_label(self, parent: QWidget, text: str) -> BodyLabel:
        lbl = BodyLabel(text, parent)
        lbl.setStyleSheet(
            f"color: {_tc('text_secondary')}; font-size: {font_size('hint')}px; font-weight: bold;"
            " margin-top: 2px;"
        )
        return lbl

    def _browse_file(self, line_edit: LineEdit) -> None:
        current = line_edit.text().strip()
        start_dir = str(Path(current).parent) if current else str(Path.home())
        if _IS_LINUX:
            path, _ = QFileDialog.getOpenFileName(
                self, "Выберите программу", start_dir,
                "Все файлы (*.*)",
            )
        else:
            path, _ = QFileDialog.getOpenFileName(
                self, "Выберите программу", start_dir,
                "Программы (*.exe);;Все файлы (*.*)",
            )
        if path:
            line_edit.setText(path)

    def load(self, config: ConfigManager) -> None:
        p = config.settings.programs
        if _IS_LINUX:
            # Linux: заполняем dropdown
            ssh_val = p.ssh_client_path or "ssh"
            for i, (_, exec_name) in enumerate(_LINUX_SSH_CLIENTS):
                if exec_name == ssh_val:
                    self.ssh_client_path.setCurrentIndex(i)
                    break
            else:
                # custom or not found — use last item
                self.ssh_client_path.setCurrentIndex(len(_LINUX_SSH_CLIENTS) - 1)

            vnc_val = p.vnc_client_path or "remmina"
            for i, (_, exec_name) in enumerate(_LINUX_VNC_CLIENTS):
                if exec_name == vnc_val:
                    self.vnc_client_path.setCurrentIndex(i)
                    break
            else:
                self.vnc_client_path.setCurrentIndex(len(_LINUX_VNC_CLIENTS) - 1)
        else:
            self.ssh_client_path.setText(p.ssh_client_path or "")
            self.vnc_client_path.setText(p.vnc_client_path or "")
            self.winscp_path.setText(p.winscp_path or "")
            self.db_client_path.setText(p.db_client_path or "")
            self.ssh_client_path.setPlaceholderText(p.get_ssh_client())
            self.vnc_client_path.setPlaceholderText(p.get_vnc_client())
            self.winscp_path.setPlaceholderText(p.get_winscp())

        self.db_args_template.setText(p.db_args_template)

        b = config.settings.builtin
        self.file_manager_start_dir.setText(b.file_manager_start_dir or "/home/tc/storage")
        self.vnc_start_mode.setCurrentIndex(
            {"window": 0, "fullscreen": 1}.get(b.vnc_start_mode, 0)
        )
        self.vnc_default_depth.setCurrentIndex(
            {8: 0, 16: 1, 32: 2}.get(b.vnc_default_depth, 2)
        )

        conn = config.settings.connection
        self.vnc_port.setText(
            str(int(conn.vnc_port)) if float(conn.vnc_port).is_integer()
            else str(conn.vnc_port)
        )
        vnc = config.settings.vnc_preview
        idx = self.vnc_quality.findText(vnc.quality)
        if idx >= 0:
            self.vnc_quality.setCurrentIndex(idx)
        self._set_vnc_color_level(vnc.color_level)

    def save(self, config: ConfigManager) -> None:
        if _IS_LINUX:
            # Linux: извлекаем executable из dropdown
            ssh_combo = self.ssh_client_path
            ssh_text = ssh_combo.currentText()
            ssh_exec = None
            for _, exec_name in _LINUX_SSH_CLIENTS:
                if ssh_text.startswith(f"{exec_name} ("):
                    ssh_exec = exec_name
                    break
            else:
                ssh_exec = None  # custom or unknown

            vnc_combo = self.vnc_client_path
            vnc_text = vnc_combo.currentText()
            vnc_exec = None
            for _, exec_name in _LINUX_VNC_CLIENTS:
                if vnc_text.startswith(f"{exec_name} ("):
                    vnc_exec = exec_name
                    break
            else:
                vnc_exec = None

            config.update(
                "programs",
                ssh_client_path=ssh_exec,
                vnc_client_path=vnc_exec,
                winscp_path=None,
                db_client_path=self.db_client_path.text().strip() or None,
                db_args_template=self.db_args_template.text().strip()
                or _EXTERNAL_DEFAULTS["db_args_template"],
            )
        else:
            config.update(
                "programs",
                ssh_client_path=self.ssh_client_path.text().strip() or None,
                vnc_client_path=self.vnc_client_path.text().strip() or None,
                winscp_path=self.winscp_path.text().strip() or None,
                db_client_path=self.db_client_path.text().strip() or None,
                db_args_template=self.db_args_template.text().strip()
                or _EXTERNAL_DEFAULTS["db_args_template"],
            )
        config.update(
            "builtin",
            file_manager_start_dir=self.file_manager_start_dir.text().strip() or "/home/tc/storage",
            vnc_start_mode=["window", "fullscreen"][self.vnc_start_mode.currentIndex()],
            vnc_default_depth=[8, 16, 32][self.vnc_default_depth.currentIndex()],
        )

        # Порт лежит в секции connection, а редактируется на этой вкладке.
        # Хранилище оставлено прежним: переносить поле в programs означало бы
        # ломать конфиг у всех, кто уже настроил программу.
        vnc_port = max(1, min(65535, int(float(self.vnc_port.text() or 5900))))
        config.update("connection", vnc_port=vnc_port)
        config.update(
            "vnc_preview",
            quality=self.vnc_quality.currentText(),
            color_level=self._get_vnc_color_level(),
        )

