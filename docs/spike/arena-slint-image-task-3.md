# Задача для арены, раунд 3: Slint 1.18 — Image из invoke-потока не перерисовывается, соседний Image из Timer — перерисовывается, в том же контейнере

Формат: **Диагноз / Патч / Пояснение**. Раунды 1–2 применены, новые факты ниже. Прошлые диагнозы (ABA по адресу буфера; пересоздание conditional; PartialEq по содержимому SharedVector) — часть из них оказалась неверной, точная семантика теперь проверена по исходникам (см. «Установлено по исходникам»).

## Симптом (неизменный)
VNC-клиент: кадры приходят в UI-поток, `set_vnc_frame(Image)` вызывается с новыми байтами, окно перерисовывается, НО VNC-Image показывает только первый кадр. Контрольный Image (test-frame, Timer 120мс, новый SharedPixelBuffer каждый тик) — двигается стабильно, В ТОМ ЖЕ родителе `screen := Rectangle { clip: true }` (проверено: relay test-frame на инстансе VncView + Image рядом).

## Установлено по исходникам slint 1.18.1 (проверено нами)
- `PartialEq for SharedImageBuffer::RGBA8` сравнивает `lhs_buffer.data.as_ptr().eq(&rhs_buffer.data.as_ptr())` — по указателю данных, не по содержимому (`graphics/image.rs:222-230`). Значит `Property<Image>::set` помечает dirty, если указатель данных сменился.
- `Image::from_rgba8` → `EmbeddedImage { cache_key: Invalid, buffer }`; глобальный кэш не участвует.
- `clone()` у `SharedPixelBuffer` — ? (не проверили глубину; см. вопрос ниже).

## Эксперименты (все выполнены, точные результаты)

**1. Свежий уникальный буфер на каждый кадр НЕ помогает.** Финальный вариант установки:
```rust
let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba, w, h); // rgba: &[u8], уникальная Vec каждый кадр
ui.set_vnc_frame(slint::Image::from_rgba8(buf));
```
Выполняется в UI-потоке внутри `slint::invoke_from_event_loop` (задача ставится reader-потоком VNC; коалесинг: максимум одна задача в очереди). Экран не обновляется. При этом:
- хэш входных `rgba` РАЗНЫЙ на сменах экрана (лог: `ui-buf hash=607cb9… → e353ee…` — подтвердили побайтовыми дампами до/после apply_patches: патчи применяются корректно, до-дамп == посдедамп для курсовных кадров, полные кадры меняют fb);
- `ui.get_vnc_frame().to_rgba8()` сразу после set возвращает ТОЛЬКО ЧТО записанные байты (проверка getter == записанное, `MATCH`);
- Windows-версия, winit; проверены femtovg И software (`renderer-software`) — симптом одинаков.

**2. Маркер-канарейка (решающий эксперимент) — противоречит любой простой модели.** В САМОМ кадре перед set вписывается мигающий угол 16×16 (c=255/0 по чётности n кадра). Пользователь видит: **угол мигает** (значит Image перерисовывается при каждом set), но остальная картинка НЕ обновляется, хотя байты fb меняются (панели 96×17, 192×32 от реакций кассы на клики — подтверждены raw-патчами и полным кадром 640×480, hash fb меняется).
Т.е. ОДИН set_vnc_frame с одним Image: угол показывает кадр n, остальная область — кадр 1?? Этого не может быть, если рисуется один и тот же Image из одного буфера. Объясните механизм.

**3. Мышь/клики живые:** PointerEvent mask=1 доходит до x11vnc (лог `cmd: Pointer { x: 415, y: 333, mask: 1 }`), серверные raw-патчи приходят и декодируются (курсор 18×18 двигается по координатам мыши), полный кадр 640×480 в начале и при изменениях. Данные — живые, проблема только в отображении.

**4. Варианты, применённые и НЕ помогшие (сводно с раундов 1–2 + новые):**
- unconditional `Image { visible: … }` вместо `if … : Image` (условие готовности вынесено в отдельный `has-frame`, `state` ставится только при изменении);
- software-рендерер (вместо femtovg) — одинаково;
- двойной буфер + `make_mut_bytes` (CoW) — одинаково;
- свежий уникальный буфер каждый кадр (`clone_from_slice`) — одинаково;
- коалесинг кадров через slot+AtomicBool — работает (applied растёт, не отстаём);
- кольцо живых Image (ABA) — не нужно и не помогло: адреса буферов и так были разные;
- relay-структура: окно-свойство `vnc-frame` → `VncView.frame` → `Image.source`. Контрольный test-frame идёт тем же relay-механизмом (окно → VncView.test-frame → Image.source) и РАБОТАЕТ от Timer.

**5. Краш-мистика (снята):** «молчаливая смерть» cc-app при подключении — оказался зависший x11vnc на кассе (порт слушал, RFB-хендшейк вис без таймаута). После `kill -9` x11vnc и добавления таймаута хендшейка — подключения стабильны. К Image это отношения не имеет.

## Текущая структура slint (существенное)
```slint
// окно
in property <image> vnc-frame;
in property <bool> vnc-has-frame;
// инстанс
VncView { frame: root.vnc-frame; has-frame: root.vnc-has-frame; ... }
// component VncView
screen := Rectangle { clip: true;
    Image { width:100%; height:100%; source: root.frame;
            image-rendering: pixelated;
            visible: root.state == "connected" && root.has-frame; }
    Image { width:60px; height:40px; x:8px; y:8px;
            source: root.test-frame; image-rendering: pixelated; }  // ← ЖИВОЙ (Timer)
    if root.state == "connected" : va := TouchArea { ... kbds := FocusScope { width:0; height:0; ... } }
}
```
VncView-инстанс находится внутри `if root.tabs.length > 0 : VerticalLayout { … }` (двухуровневая вложенность: Window > VerticalLayout(toolbar) > if > VerticalLayout > Rectangle > VncView > VerticalLayout > Rectangle(clip) > screen > Image). Slint 1.18.1, winit, Windows 11, Rust stable-gnu toolchain.

## Вопросы
1. Каким механизмом один Image может показывать мигающий угол 16×16 из свежего буфера и НЕ показывать остальную область того же буфера? Существует ли в femtovg/software частичная заливка текстуры или кэш по SUB-областям? Или рисуются два РАЗНЫХ Image (откуда)?
2. `clone()` у `SharedPixelBuffer` в 1.18.1 — глубокий или shallow (Rc)? Если shallow — влияет ли это на что-либо при уникальном `clone_from_slice`?
3. Дайте патч, который гарантированно перерисовывает Image при каждом invoke-кадре. Рассмотрите: обновление через `SharedVector` мутацию; `from_rgb8_premultiplied`; альтернативный путь — один переиспользуемый буфер + `set_rendering_notifier`; что-то ещё из практики Slint-клиентов видео-потоков (vnc-viewer, video-player примеры). Ссылки на конкретные строки 1.18.1 приветствуются.
