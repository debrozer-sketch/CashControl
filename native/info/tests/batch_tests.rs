//! Тесты батча HW-коллекторов: скрипт-батч + разрез маркеров.

use cc_info::batch;

#[test]
fn script_cats_all_files_between_markers() {
    let script = batch::hw_script();
    // пять файлов, порядок паритетен Python-коллекторам
    assert!(script.contains("cat /home/tc/storage/crystal-cash/config/modules/keyboard-config.xml"));
    assert!(script.contains(
        "cat /home/tc/storage/crystal-cash/config/plugins/customerDisplay-firich-config.xml"
    ));
    assert!(script.contains(
        "cat /home/tc/storage/crystal-cash/config/plugins/barcodeScanner-serial-config.xml"
    ));
    assert!(script
        .contains("cat /home/tc/storage/crystal-cash/config/plugins/scales-shtrih-config.xml"));
    assert!(
        script.contains("cat /home/tc/storage/crystal-cash/config/plugins/scales-massa-config.xml")
    );
    assert!(script.contains("cat /home/tc/storage/crystal-cash/config/plugins/scales-config.xml"));
    // scales-пути с 2>/dev/null (паритет _collect_from_xml)
    assert!(script.contains("scales-shtrih-config.xml 2>/dev/null"));
    // usb-листинг — тот же цикл, что в check_usb_connected
    assert!(script.contains("/sys/bus/usb/devices"));
    assert!(script.contains("idVendor"));
    assert!(script.contains("idProduct"));
    // маркеры секций
    for key in [
        "keyboard",
        "display",
        "scanner",
        "scales_shtrih",
        "scales_massa",
        "scales",
        "usb",
    ] {
        assert!(script.contains(&format!("===CC4HW:{key}===")));
    }
    // финальный exit 0: отказ cat не роняет батч
    assert!(script.trim_end().ends_with("exit 0"));
}

#[test]
fn parse_extracts_marked_sections() {
    let stdout = "==лишний вывод==\n\
                  ===CC4HW:keyboard===\n<xml>kb</xml>\n\
                  ===CC4HW:display===\n<xml>cd</xml>\n\
                  ===CC4HW:usb===\n05e0:1701\n1fc9:80a3\n";
    let sections = batch::parse_sections(stdout);
    assert_eq!(
        sections.get("keyboard").map(String::as_str),
        Some("<xml>kb</xml>")
    );
    assert_eq!(
        sections.get("display").map(String::as_str),
        Some("<xml>cd</xml>")
    );
    assert_eq!(
        sections.get("usb").map(String::as_str),
        Some("05e0:1701\n1fc9:80a3")
    );
    // секции без контента в выводе — отсутствуют, а не пустые строки
    assert!(!sections.contains_key("scanner"));
}

#[test]
fn parse_empty_file_section_is_empty_string() {
    // маркер, сразу за ним конец секции: файл не найден
    let stdout = "===CC4HW:keyboard===\n===CC4HW:display===\nсодержимое\n";
    let sections = batch::parse_sections(stdout);
    assert_eq!(sections.get("keyboard").map(String::as_str), Some(""));
    assert_eq!(
        sections.get("display").map(String::as_str),
        Some("содержимое")
    );
}

#[test]
fn parse_without_markers_is_empty_map() {
    assert!(batch::parse_sections("plain output\nno markers").is_empty());
    assert!(batch::parse_sections("").is_empty());
}

#[test]
fn parse_keeps_special_chars_in_xml() {
    let stdout = "===CC4HW:keyboard===\n\
                  <property key=\"model\" value=\"ШК2008-РФ & <x>>\" />\n";
    let sections = batch::parse_sections(stdout);
    assert_eq!(
        sections.get("keyboard").map(String::as_str),
        Some("<property key=\"model\" value=\"ШК2008-РФ & <x>>\" />")
    );
}

#[test]
fn parse_ignores_unknown_markers() {
    let stdout = "===CC4HW:future===\ndata\n===CC4HW:usb===\n05e0:1701\n";
    let sections = batch::parse_sections(stdout);
    assert!(sections.contains_key("usb"));
    assert!(!sections.contains_key("future"));
}

#[test]
fn parse_survives_separator_blanks_and_no_newline_files() {
    // Реальный кейс .97: файл без завершающего '\n' — скрипт ставит
    // пустую строку-разделитель перед каждым маркером.
    let stdout = "\n===CC4HW:keyboard===\n</moduleConfig>\n\
                  \n===CC4HW:display===\n<display/>\n\
                  \n===CC4HW:usb===\n05e0:1701\n";
    let sections = batch::parse_sections(stdout);
    assert_eq!(
        sections.get("keyboard").map(String::as_str),
        Some("</moduleConfig>")
    );
    assert_eq!(
        sections.get("display").map(String::as_str),
        Some("<display/>")
    );
    assert_eq!(sections.get("usb").map(String::as_str), Some("05e0:1701"));
}
