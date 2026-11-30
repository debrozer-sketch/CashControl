# Задача для арены: Slint Image не перерисовывается при обновлении свойства

## Контекст проекта

Desktop-приложение на Rust + Slint 1.18 (backend по умолчанию: winit + femtovg,
Windows 11). Встроенный VNC-клиент: RFB-клиент в собственном крейте `cc-core`
(поток на `tokio current_thread`), кадры уходят в event loop, там собирается
`slint::Image::from_rgba8(SharedPixelBuffer<Rgba8Pixel>)` и кладётся в свойство
окна. Требование: без смены бэкенда и без новых крейтов (кроме уже в Cargo.lock:
slint 1.18, tokio, cc-core/cc-ssh).

## Симптом

- Первый кадр VNC отображается корректно (рабочий стол кассы виден).
- Дальнейшие кадры приходят в UI (проверено диагностикой, см. факты), свойство
  обновляется, но картинка на экране НЕ меняется — застывший первый кадр.
- Видимый счётчик в StatusBar (текстовое свойство) обновляется каждый кадр —
  значит event loop жив, свойства текста перерисовываются.
- Буферы кадров различаются существенно (сравнение RGBA-дампов кадров №1 и №6 —
  100% пикселей различны), то есть данные реально меняются.

## Факты (проверено отладочными выводами)

1. Поток VNC получает `VncEvent::Frame { patches }` на каждый damage (frames=1,2,3,…).
2. Патчи накладываются в буфер; дампы буферов разных кадров различаются.
3. `slint::invoke_from_event_loop` доставляет `VncUiEvent::Frame` в event loop.
4. В event loop вызывается `ui.set_vnc_frame(Image::from_rgba8(buf))` — каждый
   раз НОВЫЙ `SharedPixelBuffer` (`clone_from_slice`), новый `Image`.
5. Текстовый счётчик кадров в StatusBar при этом visibly тикает.
6. Картинка в области VNC остаётся равной первому кадру.

## Код

### main.slint (фрагмент)

```slint
// окно (CashControlWindow)
in-out property <image> vnc-frame;
in-out property <float> vnc-fb-w: 1024;
in-out property <float> vnc-fb-h: 768;
callback vnc-pointer(float, float, int);
callback vnc-key(string, bool);

// инстанс VncView в разметке окна
VncView {
    state: root.vnc-state;
    message: root.vnc-message;
    depth: root.vnc-depth;
    frame: root.vnc-frame;      // one-way relay
    fb-w: root.vnc-fb-w;
    fb-h: root.vnc-fb-h;
    ...
}

// компонент
component VncView inherits Rectangle {
    in property <string> state;
    in property <string> message;
    in-out property <int> depth;
    in property <image> frame;
    in property <float> fb-w: 1024;
    in property <float> fb-h: 768;
    callback click(length, length);
    callback depth-selected(int);
    callback vnc-pointer(float, float, int);
    callback vnc-key(string, bool);
    VerticalLayout {
        spacing: 0px;
        Rectangle {
            vertical-stretch: 1;
            background: Theme.vnc-bg;
            clip: true;
            frame := Rectangle {
                property <float> ratio: root.fb-w > 0 && root.fb-h > 0 ? root.fb-w / root.fb-h : 4 / 3;
                property <length> fw: min(parent.width, parent.height * ratio);
                width: fw;
                height: fw / ratio;
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                background: root.state == "connected" ? Theme.vnc-screen : transparent;
                if root.state == "connected" && root.frame.width > 0 : Image {
                    width: 100%;
                    height: 100%;
                    source: root.frame;
                    image-rendering: pixelated;
                }
                if root.state == "connected" : va := TouchArea {
                    property <int> mask: 0;
                    pointer-event(e) => {
                        if (e.kind == PointerEventKind.down) { mask = 1; }
                        if (e.kind == PointerEventKind.up) { mask = 0; }
                        kbds.focus();
                        root.vnc-pointer(
                            self.mouse-x / self.width * root.fb-w,
                            self.mouse-y / self.height * root.fb-h,
                            mask);
                    }
                    kbds := FocusScope {
                        width: 0px; height: 0px;
                        key-pressed(e) => { root.vnc-key(e.text, true); accept }
                        key-released(e) => { root.vnc-key(e.text, false); accept }
                    }
                }
            }
            ...
        }
        ...
    }
}
```

### main.rs (фрагмент)

```rust
fn handle_vnc_event(
    weak: &slint::Weak<CashControlWindow>,
    ip: &str,
    ev: vnc::VncUiEvent,
) {
    let Some(ui) = weak.upgrade() else { return };
    let is_active = active_ip(&ui) == ip;
    match ev {
        vnc::VncUiEvent::Frame { w, h, rgba } => {
            if is_active {
                let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    &rgba, w as u32, h as u32,
                );
                ui.set_vnc_frame(slint::Image::from_rgba8(buf));
                ui.set_vnc_state("connected".into());
            }
        }
        ...
    }
}
```

`rgba: Arc<Vec<u8>>` — плотный RGBA8, длина ровно `w*h*4`.

## Вопрос

Почему Slint не перерисовывает `Image` при установке нового `Image::from_rgba8`
в свойство-источник, и как правильно организовать потоковую отрисовку кадров
(>10 fps) в Slint 1.18?

## Что ждём от ответа

1. Диагноз: точная причина, по которой картинка замирает (кэш текстур по ключу
   Image? семантика binding `frame: root.vnc-frame`? conditional-пересоздание
   элемента? особенность femtovg?).
2. Конкретный патч: исправленный код slint и/или rust — минимальный, без
   пересоздания структуры компонента, с сохранением маски/клавиатуры.
3. Если правильный путь — иная схема (например, один переиспользуемый буфер,
   `ImageCacheKey`, `SharedPixelBuffer::make_mut`, обновление через `Image::default()`
   + повторный set, или специальный элемент для видео) — показать рабочую версию.
4. Указать версию-зависимости: если поведение отличается между рендерерами
   (femtovg/software/skia) — сказать, как это проверить.
5. Ответ — по-русски, код — как есть; формат: «Диагноз / Патч / Пояснение».
