//! Golden-тесты: буфер ядра == буфер pyte 0.8.2 на зафиксированных
//! сценариях (векторы сгенерированы scripts/gen_vt100_vectors.py).

use std::fs;

use cc_vt100::{Emulator, Screen, Stream};

fn cells_of(screen: &Screen) -> Vec<Vec<Vec<String>>> {
    screen
        .buffer
        .iter()
        .map(|line| {
            line.iter()
                .map(|c| {
                    vec![
                        c.data.clone(),
                        c.fg.clone(),
                        c.bg.clone(),
                        if c.bold { "1" } else { "0" }.to_string(),
                        if c.italics { "1" } else { "0" }.to_string(),
                        if c.underscore { "1" } else { "0" }.to_string(),
                        if c.strikethrough { "1" } else { "0" }.to_string(),
                        if c.reverse { "1" } else { "0" }.to_string(),
                        if c.blink { "1" } else { "0" }.to_string(),
                    ]
                })
                .collect()
        })
        .collect()
}

#[test]
fn golden_vectors_match_pyte() {
    let raw = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors.json"))
        .expect("vectors.json рядом с тестом");
    let vectors: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let list = vectors.as_array().expect("массив сценариев");
    assert!(!list.is_empty());

    let mut failed = Vec::new();
    for v in list {
        let name = v["name"].as_str().unwrap();
        let seq = v["seq"].as_str().unwrap_or("");
        // seq в JSON хранится в поле "seq" (см. генератор) — запасной
        // путь: старый формат без seq пропускаем.
        if seq.is_empty() {
            continue;
        }
        let cols = v["cols"].as_u64().unwrap() as usize;
        let rows = v["rows"].as_u64().unwrap() as usize;

        let mut screen = Screen::new(cols, rows);
        let mut stream = Stream::new();
        stream.feed(seq, &mut screen);

        let want_cells: Vec<Vec<Vec<String>>> = v["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .map(|cell| {
                        cell.as_array()
                            .unwrap()
                            .iter()
                            .map(|x| match x {
                                serde_json::Value::String(s) => s.clone(),
                                serde_json::Value::Bool(true) => "1".to_string(),
                                serde_json::Value::Bool(false) => "0".to_string(),
                                other => other.to_string(),
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        let want_cursor = [
            v["cursor"][0].as_u64().unwrap() as usize,
            v["cursor"][1].as_u64().unwrap() as usize,
        ];

        let got_cells = cells_of(&screen);
        let got_cursor = [screen.cursor.x, screen.cursor.y];

        if got_cells != want_cells || got_cursor != want_cursor {
            failed.push(format!(
                "{name}: cursor got {got_cursor:?} want {want_cursor:?}"
            ));
            // Первая несовпавшая ячейка — для диагностики.
            'outer: for (y, (g, w)) in got_cells.iter().zip(want_cells.iter()).enumerate() {
                for (x, (gc, wc)) in g.iter().zip(w.iter()).enumerate() {
                    if gc != wc {
                        failed.push(format!("  {name} cell ({y},{x}): got {gc:?} want {wc:?}"));
                        break 'outer;
                    }
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "несовпадения с pyte:\n{}",
        failed.join("\n")
    );
}

#[test]
fn alternate_screen_switch_inside_one_chunk() {
    let mut emu = Emulator::new(10, 2, 0);
    emu.feed("abc\x1b[?1049hXYZ\x1b[?1049lDEF");
    assert!(!emu.in_alternate());
    let line = emu.line_at(0).unwrap();
    let text: String = line
        .iter()
        .map(|c| c.data.chars().next().unwrap_or(' '))
        .collect();
    assert!(text.starts_with("abcDEF"), "line: {text}");
}
