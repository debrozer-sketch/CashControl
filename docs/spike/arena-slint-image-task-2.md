# Задача для арены: Slint 1.18 — Image из SharedPixelBuffer не перерисовывается в потоке кадров (VNC-клиент), второй раунд

Ты — диагност с доступом к исходникам Slint 1.18.1 (crates.io), femtovg, winit. Формат ответа прежний: **Диагноз / Патч / Пояснение**. В первом раунде ты дал два ответа (ABA-кэш текстур; пересоздание conditional-элемента) — оба применены, симптомы не изменились. Ниже ВСЕ проверенные факты, полный код и результаты контрольных экспериментов. Диагнозы, опровергнутые экспериментами, повторять не нужно.

## Симптом
VNC-клиент на Slint: кадровый поток RFB кладёт кадры в `in property <image>`. Свойство обновляется (подтверждено геттером — байты свежие), окно перерисовывается (Text-счётчик в StatusBar тикает), но сам Image показывает только первый кадр и больше не меняется. Везьде одинаковая статичная картинка, не «отстающий на 2 кадра» поток.

## Окружение
- Windows 11, Rust stable-x86_64-pc-windows-gnu, slint = "1.18.1" (точная версия в Cargo.lock).
- Рендерер: пробовали и стандартный (femtovg), и software (`default-features=false, features=["std","backend-winit","renderer-software","compat-1-2"]`). Симптом ОДИНАКОВЫЙ на обоих.
- Окно: обычное winit-окно на десктопе, ничего экзотического.
- VNC-ядро: свой поток, патчи RFB накладываются в `Arc<Vec<u8>>` (640x480, RGBA), кадры передаются в UI-поток через `slint::invoke_from_event_loop`. Частота 5–30 кадров/с.

## Контрольные эксперименты (все выполнены, результаты точные)

**Эксперимент А — контрольный Image от Timer: РАБОТАЕТ.**
В корне окна `in property <image> test-frame;` + `Image { source: root.test-frame; image-rendering: pixelated; }`. Rust: `slint::Timer` 120 мс, каждый тик — НОВЫЙ `SharedPixelBuffer<Rgba8Pixel>::new(66,44)` + `make_mut_slice()` заполнение + `ui.set_test_frame(Image::from_rgba8(buf))`. Полоса бегает стабильно.

**Эксперимент Б — тот же Image (relay test-frame) внутри VncView, в точности в том же контейнере, что VNC-Image (один родитель `screen := Rectangle { clip: true }`), источник — то же свойство окна через relay: РАБОТАЕТ.** Движется рядом с застывшим VNC-Image.

**Эксперимент В — диагностические счётчики в Rust:** `apply_frame` вызывается на каждый кадр (n=1,2,3,… растёт), `active_ip` совпадает (skip не срабатывает), после `ui.set_vnc_frame(...)` геттер `ui.get_vnc_frame().to_rgba8()` возвращает байты, ПОБАЙТОВО совпадающие с только что записанными (`getter MATCH`). То есть свойство окна реально содержит свежий кадр, а на экране застывшая картинка.

**Эксперимент Г — источник VNC-Image:** source: root.frame (relay на свойстве окна vnc-frame). При этом relay test-frame из ЭТОГО ЖЕ свойства окна (через тот же механизм relay) в ЭТОМ ЖЕ контейнере работает. Разница между работающим контрольным Image и застывшим VNC-Image — только источник данных: Timer в Rust vs invoke_from_event_loop, и… больше ни в чём (оба — Image, pixelated, один родитель, один clip).

**Эксперимент Д — варианты, которые уже применены и НЕ помогли:**
1. Conditional → unconditional: `if ... : Image` заменён на постоянный `Image { visible: ... }` (по диагнозу пересоздания item'а) — не помогло.
2. Двойной буфер: `SharedPixelBuffer::make_mut_bytes()` + чередование двух буферов — не помогло (после замены на него getter MATCH сохраняется).
3. Условие существования от отдельного bool (`has-frame`), `state`/`has-frame` ставятся ТОЛЬКО при изменении значения — не помогло.
4. Coалесинг кадров (одна pending-задача в event loop, забирает последний кадр) — не помогло.
5. Software-рендерер вместо femtovg — не помогло.
6. Первый раунд: кольцо живых Image (ABA гипотеза) — адреса буферов в логе ВСЕ РАЗНЫЕ каждый кадр (ABA нет), не помогло.

## Текущий код (точные фрагменты)

### Slint: окно (свойства)
```slint
in property <image> vnc-frame;
in property <bool> vnc-has-frame;
in property <string> vnc-state;      // "idle"/"connecting"/"connected"/"error"
in property <float> vnc-fb-w;
in property <float> vnc-fb-h;
```

### Slint: инстанс VncView (глубина вкладки: Window > VerticalLayout > if root.tabs.length>0 > VerticalLayout > Rectangle > VncView)
```slint
VncView {
    state: root.vnc-state;
    frame: root.vnc-frame;
    has-frame: root.vnc-has-frame;
    fb-w: root.vnc-fb-w;
    fb-h: root.vnc-fb-h;
    ...
}
```

### Slint: component VncView (существенные части)
```slint
component VncView inherits Rectangle {
    in property <string> state;
    in property <image> frame;
    in property <bool> has-frame;
    in property <float> fb-w;
    in property <float> fb-h;
    VerticalLayout {
        Rectangle {
            vertical-stretch: 1;
            background: Theme.vnc-bg;
            clip: true;
            screen := Rectangle {
                property <float> ratio: root.fb-w > 0 && root.fb-h > 0 ? root.fb-w / root.fb-h : 4/3;
                property <length> fw: min(parent.width, parent.height * ratio);
                width: fw; height: fw / ratio;
                background: root.state == "connected" ? Theme.vnc-screen : transparent;
                Image {                       // ← ЗАСТЫВАЕТ
                    width: 100%; height: 100%;
                    source: root.frame;
                    image-rendering: pixelated;
                    visible: root.state == "connected" && root.has-frame;
                }
                Image {                       // ← КОНТРОЛЬНЫЙ, РАБОТАЕТ
                    width: 60px; height: 40px; x: 8px; y: 8px;
                    source: root.test-frame;  // relay того же окна-свойства
                    image-rendering: pixelated;
                }
                if root.state == "connected" : va := TouchArea {
                    pointer-event(e) => {
                        if (e.kind == PointerEventKind.down) { mask = 1; }
                        if (e.kind == PointerEventKind.up) { mask = 0; }
                        kbds.focus();
                        root.vnc-pointer(self.mouse-x / self.width * root.fb-w,
                                          self.mouse-y / self.height * root.fb-h, mask);
                    }
                    kbds := FocusScope { width: 0px; height: 0px; ... }
                }
            }
        }
    }
}
```

### Rust: установка кадра (UI-поток, внутри invoke_from_event_loop)
```rust
fn apply_frame(weak: &slint::Weak<CashControlWindow>, f: PendingFrame) {
    let Some(ui) = weak.upgrade() else { return };
    if active_ip(&ui) != f.ip { return; }
    SINK.with(|s| {
        let mut s = s.borrow_mut();
        let sink = s.get_or_insert_with(|| FrameSink { bufs: [SharedPixelBuffer::new(f.w, f.h), SharedPixelBuffer::new(f.w, f.h)], cur: 0 });
        // push: cur ^= 1; bufs[cur].make_mut_bytes().copy_from_slice(&f.rgba);
        //       ui.set_vnc_frame(Image::from_rgba8(bufs[cur].clone()));
        //       if !ui.get_vnc_has_frame() { ui.set_vnc_has_frame(true); }
        //       if ui.get_vnc_state() != "connected" { ui.set_vnc_state("connected".into()); }
        FrameSink::push(&mut sink.bufs, &mut sink.cur, &ui, f.w, f.h, &f.rgba);
    });
}
```
Исходный вариант (до SINK) — `Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&rgba, w, h))` на каждый кадр — вёл себя ИДЕНТИЧНО (застывший Image). То есть «новый уникальный буфер каждый кадр» и «двойной буфер» дают один и тот же застывший результат, а Timer с новым буфером каждый тик — работает.

### Rust: путь кадра из потока ядра
reader-поток VNC: `match ev { Frame => post_frame(&slot, ...), other => invoke_from_event_loop(handle_vnc_event) }`; post_frame кладёт кадр в `Mutex<Option<PendingFrame>>` + `AtomicBool scheduled`, одна задача invoke_from_event_loop → apply_frame. Коалесинг работает (applied растёт с частотой срабатывания слота).

## Вопрос
Известные объяснения исчерпаны: глобальный ImageCacheKey не участвует (Invalid by design), item не пересоздаётся, буферы уникальны, свойство получает свежие байты (getter MATCH), software-рендерер воспроизводит то же. При этом Image из ТОГО ЖЕ окна-свойства через relay в ТОМ ЖЕ контейнере от Timer — двигается. Что делает путь «invoke_from_event_loop → set property» отличным от «Timer callback → set property» для инвалидации per-item texture cache Image? Требуется точный механизм по исходникам slint 1.18.1 (item_image.rs / CachedImage / femtovg::images / software renderer) и патч. Если при чём `Image::from_rgba8(bufs[cur].clone())` (clone SharedPixelBuffer → идентичность backing storage повторяется через кадр) — покажи это в коде slint (сравнение ImageSource / Drop/PartialEq в upload-пути).

## Отдельный краш (новый, появился при добавлении контрольного Image рядом)
При подключении VNC процесс молча умирает (не паника — panic hook в cc-app-panic.log не пишет, Windows Event Log Application Id=1000 пуст, stderr заканчивается на «rfb connecting … depth=0»). Это случилось после добавления ВТОРОГО Image (контрольного) в `screen := Rectangle`. Подозрение на жёсткий краш рендера (GL/software) при двух Image с image-rendering: pixelated в одном clip-контейнере, либо на число/copy в apply_patches. Прокомментируй, если это связано с диагнозом.

Формат ответа: **Диагноз / Патч / Пояснение**, ссылки на конкретные файлы/строки slint 1.18.1.
