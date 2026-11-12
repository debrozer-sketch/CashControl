# Срез 13: VNC в cc-app — дизайн

Дата: 2026-11-12. Статус: утверждён пользователем (подход A, объём ввода — согласован).

## Зачем
Полный уход от Python: CashControl4 целиком на Rust. VNC — первый сервис тулбара
переносимый в cc-app; следом сервисы тулбара, настройки, мастер, встроенные
терминал и файловый менеджер.

## Что уже есть
- RFB-клиент в ядре: `native/core/src/vnc` — `RfbClient::connect(host, port, depth)`,
  `vnc::spawn → SessionHandle { try_next_event }`, `Cmd::SetDepth`, `Depth`, `VncEvent`
  (патчи кадров), send_pointer/send_key на уровне ядра (parity с cashcore.VncSession).
- UI: `VncView` в `main.slint` с props `state/message/depth`, кнопки Подключить/Отключить/
  Полный экран, колбэки `vnc-click`, `depth-selected`.
- Настройки: `connection.vnc_port` в serde-зеркале `config.rs`; пароль x11vnc не нужен
  (`-nopw`), ssh-пароли уже расшифровываются.

## Решения
- **Рендер — подход A (полный кадр).** Поток вкладки держит сессию ядра, собирает патчи
  в буфер, на тик конвертирует весь буфер в `SharedPixelBuffer<Rgba8Pixel>` и через
  `invoke_from_event_loop` кладёт в `in property <image> frame` у VncView. Без
  инкрементальной текстуры.
- **Жизненный цикл x11vnc — паритет с python** (`vnc_protocol._x11vnc_cmd`): «Подключить»
  → ssh exec: killall x11vnc, затем `nohup x11vnc -display $DISP -forever -shared -bg
  -listen 0.0.0.0 -rfbport {port} -nopw`; после — прямое RFB-подключение к
  `{host}:{connection.vnc_port}`. «Отключить» рвёт RFB-сессию, x11vnc остаётся работать.
- **Ввод:** мышь — полностью (pointer, масштаб координат виджет→фреймбуфер); клавиатура —
  базовая keysym-мапа (ASCII, стрелки, Enter, Backspace, Tab, Ctrl-модификаторы).
- **Состояния:** idle/connecting/connected/error + message — как в разметке; ошибки
  подключения и обрывы → error с текстом.
- **Управление:** VNC-рантайм живёт в APP-состоянии вкладки (отдельный stop-канал);
  закрытие вкладки останавливает и его; «Обновить данные» VNC не трогает.

## Не-цели среза
- Полная клавиатурная раскладка/IME, буфер обмена RFB, запись, multi-monitor,
  SSH-туннель (python ходит напрямую), файловый менеджер.

## На усмотрение исполнителя
- Тик рендера (20–40 мс), обработка resize, точные keysym-константы, размещение
  кода (модуль `native/app/src/vnc.rs`), тесты парсинга/маппинга keysym.
