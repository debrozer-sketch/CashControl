Below is a self-contained Slint static spike. It defaults to the **attached screenshot’s state**: two tabs, a connected VNC preview, four populated cards, and the status notification. The screenshot shows two more toolbar controls than the eight-control list; `match-screenshot` keeps those visible by default.

```slint
import { ScrollView } from "std-widgets.slint";

export struct CashTab {
    ip: string,
    status: string,
}

export struct InfoRow {
    label: string,
    value: string,
    style: string,
}

export struct HistoryEntry {
    icon: string,
    time: string,
    message: string,
}

component RailButton inherits Rectangle {
    in property <string> glyph;
    in property <bool> dark;
    out property <bool> hovered: hit.has-hover;
    callback activated();

    width: 40px;
    height: 40px;
    border-radius: 5px;
    border-width: 1px;
    border-color: root.dark ? #3f3f3f : #d0d0d0;
    background: hit.has-hover
        ? (root.dark ? #3d3d3d : #e0e0e0)
        : (root.dark ? #2b2b2b : #ffffff);

    Text {
        width: parent.width;
        height: parent.height;
        text: root.glyph;
        color: root.dark ? #e0e0e0 : #1a1a2e;
        font-size: 20px;
        horizontal-alignment: center;
        vertical-alignment: center;
    }

    hit := TouchArea {
        width: parent.width;
        height: parent.height;
        mouse-cursor: pointer;
        clicked => { root.activated(); }
    }
}

component ToolbarButton inherits Rectangle {
    in property <string> glyph;
    in property <string> caption;
    in property <string> tooltip;
    in property <bool> dark;
    out property <bool> hovered: hit.has-hover;
    callback activated();

    width: 36px;
    height: 50px;
    background: transparent;

    Rectangle {
        x: (parent.width - 32px) / 2;
        y: 2px;
        width: 32px;
        height: 32px;
        border-width: 1px;
        border-radius: 5px;
        border-color: root.dark ? #3f3f3f : #d0d0d0;
        background: hit.has-hover
            ? (root.dark ? #3d3d3d : #e0e0e0)
            : (root.dark ? #2b2b2b : #ffffff);

        Text {
            width: parent.width;
            height: parent.height;
            text: root.glyph;
            color: root.dark ? #e0e0e0 : #1a1a2e;
            font-size: 16px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }

        hit := TouchArea {
            width: parent.width;
            height: parent.height;
            mouse-cursor: pointer;
            clicked => { root.activated(); }
        }
    }

    Text {
        y: 35px;
        width: parent.width;
        height: 11px;
        text: root.caption;
        color: root.dark ? #aaaaaa : #555555;
        font-size: 9px;
        horizontal-alignment: center;
        overflow: elide;
    }
}

component BarButton inherits Rectangle {
    in property <string> label;
    in property <bool> dark;
    in property <bool> disabled: false;
    callback activated();

    height: 28px;
    border-width: 1px;
    border-radius: 4px;
    border-color: root.dark ? #3f3f3f : #d0d0d0;
    background: hit.has-hover && !root.disabled
        ? (root.dark ? #3d3d3d : #e0e0e0)
        : (root.dark ? #2b2b2b : #ffffff);

    Text {
        width: parent.width;
        height: parent.height;
        text: root.label;
        color: root.disabled
            ? (root.dark ? #666666 : #888888)
            : (root.dark ? #e0e0e0 : #1a1a2e);
        font-size: 12px;
        horizontal-alignment: center;
        vertical-alignment: center;
    }

    hit := TouchArea {
        width: parent.width;
        height: parent.height;
        mouse-cursor: pointer;
        clicked => {
            if (!root.disabled) { root.activated(); }
        }
    }
}

component Skeleton inherits Rectangle {
    in property <bool> dark;
    width: 190px;
    height: 39px;
    background: transparent;

    Rectangle {
        width: 190px; height: 9px;
        border-radius: 4px;
        background: root.dark ? #333333 : #e8edf5;
    }
    Rectangle {
        y: 15px; width: 150px; height: 9px;
        border-radius: 4px;
        background: root.dark ? #333333 : #e8edf5;
    }
    Rectangle {
        y: 30px; width: 110px; height: 9px;
        border-radius: 4px;
        background: root.dark ? #333333 : #e8edf5;
    }
}

component InfoCard inherits Rectangle {
    in property <string> heading;
    in property <[InfoRow]> rows;
    in property <bool> loading: false;
    in property <bool> dark;
    callback open-link(string);

    border-width: 1px;
    border-radius: 4px;
    border-color: root.dark ? #3f3f3f : #d0d0d0;
    background: root.dark ? #2b2b2b : #ffffff;

    Text {
        x: 8px; y: 6px;
        width: parent.width - 16px;
        height: 18px;
        text: root.heading;
        font-size: 13px;
        font-weight: 700;
        color: root.dark ? #e0e0e0 : #1a1a2e;
    }

    for row[i] in root.rows: Rectangle {
        x: 22px;
        y: 26px + i * 16px;
        width: parent.width - 30px;
        height: 16px;
        visible: !root.loading;
        background: transparent;

        HorizontalLayout {
            width: parent.width;
            height: parent.height;
            spacing: 3px;

            Text {
                text: row.label;
                font-size: 12px;
                font-weight: 700;
                color: row.style == "warning"
                    ? (root.dark ? #ffa726 : #ff9800)
                    : row.style == "error"
                        ? (root.dark ? #ef5350 : #f44336)
                        : (root.dark ? #e0e0e0 : #1a1a2e);
            }

            Text {
                text: row.value;
                horizontal-stretch: 1;
                font-size: 12px;
                font-italic: row.style == "muted";
                overflow: elide;
                color: row.style == "link"
                    ? (root.dark ? #5ba3e6 : #1565c0)
                    : row.style == "error"
                        ? (root.dark ? #ef5350 : #f44336)
                        : row.style == "muted"
                            ? (root.dark ? #aaaaaa : #555555)
                            : (root.dark ? #e0e0e0 : #1a1a2e);
            }
        }

        TouchArea {
            visible: row.style == "link";
            width: parent.width;
            height: parent.height;
            mouse-cursor: pointer;
            clicked => { root.open-link(row.value); }
        }
    }

    Skeleton {
        x: 22px;
        y: 26px;
        dark: root.dark;
        visible: root.loading;
    }
}

export component CashControlWindow inherits Window {
    title: "CashControl v3.8.8_beta1";
    width: 960px;
    height: 640px;
    min-width: 960px;
    min-height: 640px;
    default-font-family: "Segoe UI";

    in property <bool> dark-mode: false;
    in property <bool> match-screenshot: true;

    in property <[CashTab]> tabs: [
        { ip: "172.18.105.97", status: "online" },
        { ip: "192.168.66.9", status: "online" },
    ];
    in-out property <int> active-index: 0;
    in-out property <bool> entering-ip: false;
    in-out property <bool> status-expanded: false;
    in-out property <string> vnc-state: "connected";
    in-out property <bool> ctrl-held: false;

    in property <bool> use-demo-framebuffer: true;
    in property <image> framebuffer;
    in property <bool> info-connecting: false;
    in property <bool> loading-cash: false;
    in property <bool> loading-hardware: false;
    in property <bool> loading-other: false;
    in property <bool> collecting: false;
    in property <string> collect-stage: "Сбор информации";
    in property <int> collect-percent: 60;
    in property <string> collect-percent-text: "60%";
    in property <string> collect-time: "00:12";
    in property <string> collect-folder: "Папка";
    in property <bool> problem-fix-available: false;

    // The screenshot contains a recent notification. Set this to ""
    // for the specification's ordinary "Активная касса: <ip>" status.
    in property <string> status-event:
        "БД: 192.168.66.9: Подключено к sco_v3";

    in property <[HistoryEntry]> history: [
        {
            icon: "●",
            time: "12:56",
            message: "БД: 192.168.66.9: Подключено к sco_v3",
        },
    ];

    callback add-tab-requested(string);
    callback close-tab-requested(int);
    callback rename-tab-requested(int, string);
    callback reorder-tab-requested(int, length);
    callback action(string);
    callback open-link(string);
    callback vnc-click(length, length);

    property <string> ip-draft: "";
    property <string> rename-draft: "";
    property <int> renaming-index: -1;
    property <int> context-index: -1;
    in-out property <float> split-fraction: 0.4;

    property <color> page-bg: root.dark-mode ? #2b2b2b : #f3f3f3;
    property <color> surface: root.dark-mode ? #2b2b2b : #ffffff;
    property <color> ink: root.dark-mode ? #e0e0e0 : #1a1a2e;
    property <color> secondary-ink: root.dark-mode ? #aaaaaa : #555555;
    property <color> line: root.dark-mode ? #3f3f3f : #d0d0d0;
    property <color> hover-bg: root.dark-mode ? #3d3d3d : #e0e0e0;
    property <color> success-ink: root.dark-mode ? #66bb6a : #4caf50;
    property <color> error-ink: root.dark-mode ? #ef5350 : #f44336;
    property <string> active-ip:
        root.active-index >= 0 && root.active-index < root.tabs.length
            ? root.tabs[root.active-index].ip : "";

    property <string> toolbar-tip:
        restart.hovered ? restart.tooltip :
        reboot.hovered ? reboot.tooltip :
        vnc-tool.hovered ? vnc-tool.tooltip :
        ssh.hovered ? ssh.tooltip :
        winscp.hovered ? winscp.tooltip :
        database.hovered ? database.tooltip :
        logs.hovered ? logs.tooltip :
        keyboard.hovered ? keyboard.tooltip :
        refresh.hovered ? refresh.tooltip :
        commands.hovered ? commands.tooltip : "";

    background: root.page-bg;

    init => { keyboard-focus.focus(); }

    keyboard-focus := FocusScope {
        width: parent.width;
        height: parent.height;

        key-pressed(event) => {
            root.ctrl-held = event.modifiers.control;

            if (event.modifiers.control && (event.text == "t" || event.text == "T")) {
                root.entering-ip = true;
                return accept;
            }
            if (event.modifiers.control && event.modifiers.shift
                && (event.text == "r" || event.text == "R")) {
                root.action("reboot-terminal"); return accept;
            }
            if (event.modifiers.control && event.modifiers.shift
                && (event.text == "v" || event.text == "V")) {
                root.action("external-vnc"); return accept;
            }
            if (event.modifiers.control && (event.text == "s" || event.text == "S")) {
                root.action("ssh"); return accept;
            }
            if (event.modifiers.control && (event.text == "w" || event.text == "W")) {
                root.action("winscp"); return accept;
            }
            if (event.modifiers.control && (event.text == "d" || event.text == "D")) {
                root.action("postgres"); return accept;
            }
            if (event.modifiers.control && (event.text == "r" || event.text == "R")) {
                root.action("restart-pos"); return accept;
            }
            if (event.modifiers.control && (event.text == "v" || event.text == "V")) {
                root.action("embedded-vnc"); return accept;
            }
            if (event.text == Key.F5) { root.action("refresh-info"); return accept; }
            if (event.text == Key.F6) { root.action("postgres"); return accept; }
            if (event.text == Key.F7) { root.action("keyboard-layout"); return accept; }
            if (event.text == Key.F8) { root.action("commands"); return accept; }
            return reject;
        }

        key-released(event) => {
            root.ctrl-held = event.modifiers.control;
            return reject;
        }

        HorizontalLayout {
            width: parent.width;
            height: parent.height;
            spacing: 0px;

            // 48 px icon rail.
            Rectangle {
                width: 48px;
                background: root.page-bg;

                VerticalLayout {
                    width: parent.width;
                    height: parent.height;
                    padding-left: 4px;
                    padding-right: 4px;
                    padding-top: 8px;
                    padding-bottom: 8px;
                    spacing: 4px;

                    settings := RailButton {
                        glyph: "⚙"; dark: root.dark-mode;
                        activated => { root.action("settings"); }
                    }
                    Rectangle {
                        width: 40px; height: 1px; background: root.line;
                    }
                    editor := RailButton {
                        glyph: "✎"; dark: root.dark-mode;
                        activated => { root.action("command-editor"); }
                    }
                    Rectangle {
                        width: 40px; height: 1px; background: root.line;
                    }

                    Rectangle { vertical-stretch: 1; background: transparent; }

                    Rectangle {
                        width: 40px; height: 1px; background: root.line;
                    }
                    journal := RailButton {
                        glyph: "◴"; dark: root.dark-mode;
                        activated => { root.status-expanded = !root.status-expanded; }
                    }
                    if (!root.match-screenshot) : Rectangle {
                        width: 40px; height: 1px; background: root.line;
                    }
                    about := RailButton {
                        glyph: "ⓘ"; dark: root.dark-mode;
                        activated => { root.action("about"); }
                    }
                }
            }

            // Sidebar separator, inset 8 px vertically.
            Rectangle {
                width: 1px;
                background: transparent;
                Rectangle {
                    y: 8px;
                    width: 1px;
                    height: parent.height - 16px;
                    background: root.line;
                }
            }

            // Right panel: 4 px margins, 2 px inter-item spacing.
            Rectangle {
                horizontal-stretch: 1;
                background: root.page-bg;

                VerticalLayout {
                    width: parent.width;
                    height: parent.height;
                    padding: 4px;
                    spacing: 2px;

                    // Tabs.
                    Rectangle {
                        height: 40px;
                        background: transparent;

                        HorizontalLayout {
                            width: parent.width;
                            height: parent.height;
                            padding-left: 6px;
                            spacing: 2px;

                            for tab[i] in root.tabs: Rectangle {
                                width: 220px;
                                max-width: 220px;
                                height: 40px;
                                background: transparent;

                                Rectangle {
                                    x: 2px; y: 4px;
                                    width: 216px; height: 35px;
                                    border-radius: 4px;
                                    border-width: root.active-index == i ? 1px : 0px;
                                    border-color: root.line;
                                    background: root.active-index == i
                                        ? root.surface
                                        : tab-hit.has-hover ? root.hover-bg : transparent;
                                }

                                Rectangle {
                                    x: 12px; y: 14px;
                                    width: 12px; height: 12px;
                                    border-radius: 6px;
                                    background: tab.status == "online"
                                        ? root.success-ink
                                        : tab.status == "connecting"
                                            ? (root.dark-mode ? #ffa726 : #ff9800)
                                            : tab.status == "error"
                                                ? root.error-ink : #888888;
                                }

                                Text {
                                    x: 32px; y: 4px;
                                    width: 163px; height: 35px;
                                    visible: root.renaming-index != i;
                                    text: tab.ip;
                                    color: root.active-index == i
                                        ? root.ink : root.secondary-ink;
                                    font-size: 12px;
                                    vertical-alignment: center;
                                    overflow: elide;
                                }

                                Rectangle {
                                    x: 2px; y: 38px;
                                    width: 216px; height: 2px;
                                    visible: root.active-index == i || tab-hit.has-hover;
                                    background: root.active-index == i ? #0078d4 : root.line;
                                }

                                tab-hit := TouchArea {
                                    width: parent.width;
                                    height: parent.height;
                                    mouse-cursor: pointer;
                                    clicked => { root.active-index = i; }
                                    double-clicked => {
                                        root.renaming-index = i;
                                        root.rename-draft = tab.ip;
                                    }
                                    moved => {
                                        if (tab-hit.pressed) {
                                            root.reorder-tab-requested(i, tab-hit.mouse-x);
                                        }
                                    }
                                    pointer-event(event) => {
                                        if (event.kind == PointerEventKind.down
                                            && event.button == PointerEventButton.right) {
                                            root.context-index = i;
                                        }
                                    }
                                }

                                Rectangle {
                                    x: 29px; y: 6px;
                                    width: 170px; height: 28px;
                                    visible: root.renaming-index == i;
                                    background: root.surface;
                                    border-width: 1px;
                                    border-color: #0078d4;
                                }
                                TextInput {
                                    x: 33px; y: 8px;
                                    width: 162px; height: 24px;
                                    visible: root.renaming-index == i;
                                    text <=> root.rename-draft;
                                    color: root.ink;
                                    font-size: 12px;
                                    accepted => {
                                        root.rename-tab-requested(i, root.rename-draft);
                                        root.renaming-index = -1;
                                    }
                                }

                                Text {
                                    x: 197px; y: 5px;
                                    width: 20px; height: 30px;
                                    visible: tab-hit.has-hover
                                        || (root.match-screenshot && root.active-index == i);
                                    text: "×";
                                    color: root.secondary-ink;
                                    font-size: 16px;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                                TouchArea {
                                    x: 197px; y: 5px;
                                    width: 20px; height: 30px;
                                    visible: tab-hit.has-hover
                                        || (root.match-screenshot && root.active-index == i);
                                    mouse-cursor: pointer;
                                    clicked => { root.close-tab-requested(i); }
                                }
                            }

                            Rectangle {
                                width: 32px; height: 40px;
                                visible: !root.entering-ip;
                                background: transparent;
                                Text {
                                    width: parent.width; height: parent.height;
                                    text: "+";
                                    color: root.secondary-ink;
                                    font-size: 20px;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                                TouchArea {
                                    width: parent.width; height: parent.height;
                                    mouse-cursor: pointer;
                                    clicked => { root.entering-ip = true; }
                                }
                            }

                            if (root.entering-ip) : Rectangle {
                                width: 180px; height: 28px;
                                background: root.surface;
                                border-width: 1px;
                                border-color: #0078d4;
                                TextInput {
                                    x: 4px; y: 2px;
                                    width: parent.width - 8px;
                                    height: parent.height - 4px;
                                    text <=> root.ip-draft;
                                    color: root.ink;
                                    font-size: 12px;
                                    accepted => {
                                        root.add-tab-requested(root.ip-draft);
                                        root.ip-draft = "";
                                        root.entering-ip = false;
                                    }
                                }
                            }

                            Rectangle { horizontal-stretch: 1; background: transparent; }
                        }
                    }

                    // 54 px cash toolbar.
                    if (root.active-index >= 0) : Rectangle {
                        height: 54px;
                        background: transparent;

                        HorizontalLayout {
                            width: parent.width; height: parent.height;
                            padding-left: 4px; padding-right: 4px;
                            padding-top: 2px; padding-bottom: 2px;
                            spacing: 6px;

                            restart := ToolbarButton {
                                glyph: "⟳";
                                caption: root.match-screenshot ? "Рестарт" : "Обновить";
                                tooltip: "Перезагрузка ПО (cash restart)";
                                dark: root.dark-mode;
                                activated => { root.action("restart-pos"); }
                            }
                            reboot := ToolbarButton {
                                glyph: "⏻";
                                caption: root.match-screenshot ? "Ребут" : "Питание";
                                tooltip: "Перезагрузка кассы (reboot)";
                                dark: root.dark-mode;
                                activated => { root.action("reboot-terminal"); }
                            }
                            vnc-tool := ToolbarButton {
                                glyph: "◉"; caption: "VNC";
                                tooltip: "VNC - удалённый просмотр экрана кассы";
                                dark: root.dark-mode;
                                activated => { root.action("embedded-vnc"); }
                            }
                            ssh := ToolbarButton {
                                glyph: "▣"; caption: "SSH";
                                tooltip: "SSH - консоль (встроенный или KiTTY)";
                                dark: root.dark-mode;
                                activated => { root.action("ssh"); }
                            }
                            winscp := ToolbarButton {
                                glyph: "▱"; caption: "WinSCP";
                                tooltip: "WinSCP - файловый менеджер";
                                dark: root.dark-mode;
                                activated => { root.action("winscp"); }
                            }
                            database := ToolbarButton {
                                glyph: "▥"; caption: "БД";
                                tooltip: "PostgreSQL - редактор баз данных";
                                dark: root.dark-mode;
                                activated => { root.action("postgres"); }
                            }
                            logs := ToolbarButton {
                                glyph: "⇩"; caption: "Логи";
                                tooltip: "Сбор логов с кассы в архив";
                                dark: root.dark-mode;
                                activated => { root.action("logs"); }
                            }
                            keyboard := ToolbarButton {
                                width: root.match-screenshot ? 52px : 36px;
                                glyph: "⚄";
                                caption: root.match-screenshot ? "Клавиатура" : "";
                                tooltip: "Раскладка клавиатуры";
                                dark: root.dark-mode;
                                activated => { root.action("keyboard-layout"); }
                            }
                            refresh := ToolbarButton {
                                visible: root.match-screenshot;
                                width: 44px;
                                glyph: "◉"; caption: "Обновить";
                                tooltip: "Обновить информацию о кассе";
                                dark: root.dark-mode;
                                activated => { root.action("refresh-info"); }
                            }
                            commands := ToolbarButton {
                                visible: root.match-screenshot;
                                width: 48px;
                                glyph: "⇅"; caption: "Команды";
                                tooltip: "Редактор команд";
                                dark: root.dark-mode;
                                activated => { root.action("commands"); }
                            }

                            Rectangle { horizontal-stretch: 1; background: transparent; }
                        }
                    }

                    // Stretching session area.
                    Rectangle {
                        vertical-stretch: 1;
                        background: root.page-bg;

                        Text {
                            visible: root.active-index < 0;
                            x: 40px;
                            y: (parent.height - 40px) / 2;
                            width: parent.width - 80px;
                            height: 40px;
                            text: "Нажмите «+» или Ctrl+T, чтобы добавить кассу";
                            color: root.secondary-ink;
                            font-size: 16px;
                            horizontal-alignment: center;
                            vertical-alignment: center;
                        }

                        VerticalLayout {
                            visible: root.active-index >= 0;
                            width: parent.width;
                            height: parent.height;
                            padding-top: 4px;
                            spacing: 0px;

                            // 2:3 preview/info split with a 1 px handle.
                            HorizontalLayout {
                                vertical-stretch: 1;
                                spacing: 0px;

                                Rectangle {
                                    width: (parent.width - 1px) * root.split-fraction;
                                    min-width: 300px;
                                    min-height: 120px;
                                    background: #1a1a2e;

                                    // Drawn approximation of the screenshot's login frame.
                                    if (root.vnc-state == "connected"
                                        && root.use-demo-framebuffer) : Rectangle {
                                        width: parent.width;
                                        height: parent.width * 0.75;
                                        y: (parent.height - 28px - parent.width * 0.75) / 2;
                                        background: #6e95ae;

                                        Rectangle {
                                            x: 6px;
                                            y: parent.height - 59px;
                                            width: parent.width - 12px;
                                            height: 36px;
                                            border-radius: 4px;
                                            background: #ffffff;

                                            Text {
                                                x: 6px; y: 3px;
                                                width: parent.width - 12px;
                                                height: 15px;
                                                text: "Для входа введите пароль";
                                                color: #1a1a2e;
                                                font-size: 11px;
                                            }
                                            Text {
                                                x: 6px; y: 18px;
                                                width: parent.width - 12px;
                                                height: 17px;
                                                text: "Введите пароль";
                                                color: #cbcbb0;
                                                font-size: 14px;
                                                horizontal-alignment: right;
                                            }
                                        }

                                        Rectangle {
                                            y: parent.height - 16px;
                                            width: parent.width;
                                            height: 16px;
                                            background: #343b38;
                                            Text {
                                                x: 4px;
                                                width: parent.width - 8px;
                                                height: parent.height;
                                                text: "Вход не выполнен                                      12:56";
                                                color: #eeeecc;
                                                font-size: 7px;
                                                vertical-alignment: center;
                                            }
                                        }
                                    }

                                    if (root.vnc-state == "connected"
                                        && !root.use-demo-framebuffer) : Image {
                                        width: parent.width;
                                        height: parent.height - 28px;
                                        source: root.framebuffer;
                                        image-fit: contain;
                                    }

                                    if (root.vnc-state == "connecting") : Text {
                                        y: (parent.height - 50px) / 2;
                                        width: parent.width;
                                        height: 50px;
                                        text: "⏳  Подключение…\n" + root.active-ip;
                                        color: #888888;
                                        font-size: 14px;
                                        horizontal-alignment: center;
                                        vertical-alignment: center;
                                    }

                                    if (root.vnc-state == "error") : Text {
                                        y: (parent.height - 40px) / 2;
                                        width: parent.width;
                                        height: 40px;
                                        text: "⚠  Ошибка подключения VNC";
                                        color: #f44336;
                                        font-size: 14px;
                                        horizontal-alignment: center;
                                        vertical-alignment: center;
                                    }

                                    if (root.vnc-state == "connected") : Rectangle {
                                        y: parent.height - 28px;
                                        width: parent.width;
                                        height: 28px;
                                        background: #707078;

                                        HorizontalLayout {
                                            x: 6px; y: 4px;
                                            height: 20px;
                                            spacing: 4px;

                                            for depth[i] in ["8 бит", "16 бит", "32 бит"]: Rectangle {
                                                width: 52px; height: 20px;
                                                border-radius: 4px;
                                                background: i == 0 ? #4285d4 : #555762;
                                                Text {
                                                    width: parent.width;
                                                    height: parent.height;
                                                    text: depth;
                                                    color: #ffffff;
                                                    font-size: 11px;
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                        }
                                    }

                                    TouchArea {
                                        visible: root.vnc-state == "connected";
                                        width: parent.width;
                                        height: parent.height - 28px;
                                        clicked => {
                                            root.vnc-click(self.mouse-x, self.mouse-y);
                                        }
                                    }
                                }

                                Rectangle {
                                    width: 1px;
                                    background: root.line;
                                }

                                Rectangle {
                                    horizontal-stretch: 1;
                                    min-width: 400px;
                                    background: root.page-bg;

                                    VerticalLayout {
                                        width: parent.width;
                                        height: parent.height;
                                        spacing: 0px;

                                        if (root.collecting) : Rectangle {
                                            height: 28px;
                                            background: root.page-bg;

                                            HorizontalLayout {
                                                width: parent.width;
                                                height: parent.height;
                                                padding-left: 8px;
                                                padding-right: 8px;
                                                spacing: 6px;

                                                Text {
                                                    width: 110px;
                                                    text: root.collect-stage;
                                                    color: root.secondary-ink;
                                                    font-size: 11px;
                                                    overflow: elide;
                                                    vertical-alignment: center;
                                                }

                                                Rectangle {
                                                    horizontal-stretch: 1;
                                                    height: 10px;
                                                    border-radius: 4px;
                                                    background: root.dark-mode
                                                        ? #333333 : #e8edf5;
                                                    Rectangle {
                                                        width: parent.width
                                                            * (root.collect-percent / 100.0);
                                                        height: parent.height;
                                                        border-radius: 4px;
                                                        background: #0078d4;
                                                    }
                                                }

                                                Text {
                                                    width: 30px;
                                                    text: root.collect-percent-text;
                                                    color: root.secondary-ink;
                                                    font-size: 11px;
                                                }
                                                Text {
                                                    width: 38px;
                                                    text: root.collect-time;
                                                    color: root.secondary-ink;
                                                    font-size: 11px;
                                                }
                                                Rectangle {
                                                    width: 75px;
                                                    height: 24px;
                                                    Text {
                                                        width: parent.width;
                                                        height: parent.height;
                                                        text: root.collect-folder;
                                                        color: root.dark-mode
                                                            ? #5ba3e6 : #1565c0;
                                                        font-size: 11px;
                                                        overflow: elide;
                                                        vertical-alignment: center;
                                                    }
                                                    TouchArea {
                                                        width: parent.width;
                                                        height: parent.height;
                                                        mouse-cursor: pointer;
                                                        clicked => {
                                                            root.action("open-collect-folder");
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        ScrollView {
                                            vertical-stretch: 1;

                                            VerticalLayout {
                                                width: parent.width;
                                                padding-left: 8px;
                                                padding-right: 8px;
                                                padding-top: 8px;
                                                padding-bottom: 8px;
                                                spacing: 12px;

                                                if (root.info-connecting) : Text {
                                                    height: 24px;
                                                    text: "Подключение...";
                                                    color: root.secondary-ink;
                                                    font-size: 14px;
                                                }

                                                if (!root.info-connecting) : InfoCard {
                                                    height: 101px;
                                                    heading: "Касса";
                                                    dark: root.dark-mode;
                                                    loading: root.loading-cash;
                                                    rows: [
                                                        { label: "Тип кассы:", value: "pos", style: "" },
                                                        { label: "Версия ПО:", value: "10.5.1.8", style: "" },
                                                        { label: "Процессор:", value: "Intel(R) Celeron(R) CPU J1900 @ 1.99GHz", style: "" },
                                                        { label: "ОС:", value: "ubuntu 22.04", style: "" },
                                                    ];
                                                    open-link(value) => { root.open-link(value); }
                                                }

                                                if (!root.info-connecting) : InfoCard {
                                                    height: 133px;
                                                    heading: "Оборудование";
                                                    dark: root.dark-mode;
                                                    loading: root.loading-hardware;
                                                    rows: [
                                                        { label: "ФР подключён:", value: "COM1", style: "" },
                                                        { label: "Дисплей покупателя:", value: "COM2 (Штрих-Т)", style: "" },
                                                        { label: "Клавиатура:", value: "QWERTY клавиатура", style: "" },
                                                        { label: "Банк:", value: "COM9 (EnableUSB)", style: "" },
                                                        { label: "Сканер N1:", value: "Zebra DS2208/DS9308 (COM-USB) — подключено", style: "link" },
                                                        { label: "Сканер N2:", value: "CSI Scancube / Scan Heart — отключено", style: "link" },
                                                    ];
                                                    open-link(value) => { root.open-link(value); }
                                                }

                                                if (!root.info-connecting) : InfoCard {
                                                    height: 85px;
                                                    heading: "Прочее";
                                                    dark: root.dark-mode;
                                                    loading: root.loading-other;
                                                    rows: [
                                                        { label: "DNS:", value: "172.18.0.202, 77.88.8.8", style: "" },
                                                        { label: "Loymax:", value: "setkya0021005", style: "" },
                                                        { label: "QRID (Газпром СБП):", value: "cashLinkQrId пустой", style: "muted" },
                                                    ];
                                                    open-link(value) => { root.open-link(value); }
                                                }

                                                if (!root.info-connecting) : Rectangle {
                                                    height: 50px;
                                                    border-width: 1px;
                                                    border-radius: 4px;
                                                    border-color: root.line;
                                                    background: root.surface;

                                                    Text {
                                                        x: 8px; y: 6px;
                                                        width: parent.width - 16px;
                                                        height: 18px;
                                                        text: "Проблемы";
                                                        color: root.ink;
                                                        font-size: 13px;
                                                        font-weight: 700;
                                                    }

                                                    Text {
                                                        x: 22px; y: 26px;
                                                        width: parent.width - 108px;
                                                        height: 16px;
                                                        text: "Банк: EnableUSB=1";
                                                        color: root.dark-mode
                                                            ? #ffa726 : #ff9800;
                                                        font-size: 12px;
                                                    }

                                                    BarButton {
                                                        visible: root.problem-fix-available;
                                                        x: parent.width - 78px;
                                                        y: 23px;
                                                        width: 68px;
                                                        height: 22px;
                                                        label: "Исправить";
                                                        dark: root.dark-mode;
                                                        activated => { root.action("fix-problem"); }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // Fixed 40 px VNC bar.
                            Rectangle {
                                height: 40px;
                                background: root.page-bg;

                                HorizontalLayout {
                                    width: parent.width;
                                    height: parent.height;
                                    padding-left: 6px;
                                    padding-right: 6px;
                                    padding-top: 4px;
                                    padding-bottom: 4px;
                                    spacing: 6px;

                                    BarButton {
                                        visible: root.vnc-state != "connected";
                                        width: 96px;
                                        label: "Подключить";
                                        dark: root.dark-mode;
                                        disabled: root.vnc-state == "connecting";
                                        activated => {
                                            root.vnc-state = "connecting";
                                            root.action("vnc-connect");
                                        }
                                    }
                                    BarButton {
                                        visible: root.vnc-state == "connected";
                                        width: 96px;
                                        label: "Отключить";
                                        dark: root.dark-mode;
                                        activated => {
                                            root.vnc-state = "idle";
                                            root.action("vnc-disconnect");
                                        }
                                    }
                                    BarButton {
                                        width: 140px;
                                        label: "↗  Полный экран";
                                        dark: root.dark-mode;
                                        activated => { root.action("vnc-fullscreen"); }
                                    }
                                    Text {
                                        width: 190px;
                                        text: root.vnc-state == "connected"
                                            ? "подключено"
                                            : root.vnc-state == "connecting"
                                                ? "⏳ Подключение к " + root.active-ip + "…"
                                                : root.vnc-state == "error" ? "ошибка" : "";
                                        color: root.vnc-state == "connected"
                                            ? root.success-ink
                                            : root.vnc-state == "error"
                                                ? root.error-ink : root.secondary-ink;
                                        font-size: 11px;
                                        vertical-alignment: center;
                                        overflow: elide;
                                    }
                                    Rectangle {
                                        horizontal-stretch: 1;
                                        background: transparent;
                                    }
                                }
                            }
                        }
                    }

                    // Collapsed 28 px / expanded 200 px status area.
                    Rectangle {
                        height: root.status-expanded ? 200px : 28px;
                        background: root.page-bg;

                        Rectangle {
                            width: parent.width;
                            height: 1px;
                            background: root.line;
                        }
                        Text {
                            x: 8px; y: 1px;
                            width: 20px; height: 27px;
                            text: root.status-expanded ? "▼" : "▲";
                            color: root.ink;
                            font-size: 11px;
                            vertical-alignment: center;
                        }
                        TouchArea {
                            x: 4px; y: 1px;
                            width: 26px; height: 27px;
                            mouse-cursor: pointer;
                            clicked => {
                                root.status-expanded = !root.status-expanded;
                            }
                        }
                        Text {
                            x: 30px; y: 1px;
                            width: parent.width - 38px;
                            height: 27px;
                            text: root.status-event != "" ? root.status-event
                                : root.active-ip == "" ? "Готово"
                                : "Активная касса: " + root.active-ip;
                            color: root.status-event != ""
                                ? root.success-ink : root.secondary-ink;
                            font-size: 11px;
                            vertical-alignment: center;
                            overflow: elide;
                        }

                        ScrollView {
                            visible: root.status-expanded;
                            x: 8px; y: 28px;
                            width: parent.width - 16px;
                            height: parent.height - 28px;

                            VerticalLayout {
                                width: parent.width;
                                spacing: 2px;

                                for entry in root.history: HorizontalLayout {
                                    height: 24px;
                                    spacing: 6px;
                                    Text {
                                        width: 16px;
                                        text: entry.icon;
                                        color: root.success-ink;
                                        font-size: 11px;
                                    }
                                    Text {
                                        width: 48px;
                                        text: entry.time;
                                        color: root.secondary-ink;
                                        font-size: 11px;
                                    }
                                    Text {
                                        horizontal-stretch: 1;
                                        text: entry.message;
                                        color: root.ink;
                                        font-size: 11px;
                                        overflow: elide;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Overlays: neither takes space from the session.
        Rectangle {
            visible: root.ctrl-held && root.active-index >= 0;
            x: 53px; y: 102px;
            width: parent.width - 60px;
            height: 23px;
            background: root.dark-mode ? #0a3a6b : #e6f1fb;
            border-width: 1px;
            border-color: #0078d4;
            Text {
                x: 8px;
                width: parent.width - 16px;
                height: parent.height;
                text: "Ctrl+T вкладка · Ctrl+S SSH · Ctrl+W WinSCP · Ctrl+D БД · Ctrl+R рестарт · F5 инфо · F7 раскладка · F8 команды";
                color: root.ink;
                font-size: 11px;
                vertical-alignment: center;
                overflow: elide;
            }
        }

        Rectangle {
            visible: settings.hovered || editor.hovered
                || journal.hovered || about.hovered;
            x: 48px;
            y: settings.hovered ? 8px
                : editor.hovered ? 57px
                : journal.hovered ? root.height - 92px
                : root.height - 48px;
            width: 152px; height: 24px;
            border-width: 1px;
            border-color: root.line;
            background: root.surface;
            Text {
                x: 7px;
                width: parent.width - 14px;
                height: parent.height;
                text: settings.hovered ? "Настройки"
                    : editor.hovered ? "Редактор команд"
                    : journal.hovered ? "Журнал действий" : "О программе";
                color: root.ink;
                font-size: 11px;
                vertical-alignment: center;
            }
        }

        Rectangle {
            visible: root.toolbar-tip != "" && root.active-index >= 0;
            x: 59px; y: 103px;
            width: 340px; height: 24px;
            border-width: 1px;
            border-color: root.line;
            background: root.surface;
            Text {
                x: 7px;
                width: parent.width - 14px;
                height: parent.height;
                text: root.toolbar-tip;
                color: root.ink;
                font-size: 11px;
                vertical-alignment: center;
                overflow: elide;
            }
        }

        Rectangle {
            visible: root.context-index >= 0;
            x: 60px + root.context-index * 220px;
            y: 42px;
            width: 124px; height: 62px;
            border-width: 1px;
            border-color: root.line;
            background: root.surface;

            Text {
                x: 8px; y: 3px;
                width: parent.width - 16px; height: 26px;
                text: "Обновить";
                color: root.ink; font-size: 12px;
                vertical-alignment: center;
            }
            TouchArea {
                y: 2px; width: parent.width; height: 28px;
                clicked => {
                    root.action("refresh-info");
                    root.context-index = -1;
                }
            }
            Text {
                x: 8px; y: 32px;
                width: parent.width - 16px; height: 26px;
                text: "Закрыть";
                color: root.ink; font-size: 12px;
                vertical-alignment: center;
            }
            TouchArea {
                y: 31px; width: parent.width; height: 28px;
                clicked => {
                    root.close-tab-requested(root.context-index);
                    root.context-index = -1;
                }
            }
        }
    }
}
```

The `add-tab-requested` handler should normalize the submitted IP with `raw.replace(',', ".")` before updating `tabs`. The other callbacks are the integration points for VNC, actions, links, tab-model changes, and SFTP file drops; the drawn login frame is only the screenshot-matching static preview.