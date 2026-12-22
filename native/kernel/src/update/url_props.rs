use super::url::{join_source, resolve_item_url, UrlError};

#[test]
fn regress_url_policy() {
    assert_eq!(
        join_source("https://ex.com/upd/manifest.json", "app.exe").unwrap(),
        "https://ex.com/upd/app.exe"
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "app.exe").unwrap(),
        "https://ex.com/upd/app.exe"
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "http://ex.com/app.exe"),
        Err(UrlError::HttpDowngrade)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "file:///c:/x.exe"),
        Err(UrlError::UnsupportedScheme)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "\\\\evil\\share\\x.exe"),
        Err(UrlError::Unc)
    );
    assert_eq!(
        join_source("https://ex.com/upd/manifest.json", "/app.exe"),
        Err(UrlError::AbsoluteRel)
    );
    assert_eq!(
        join_source("C:\\CashControl", "app.exe").unwrap(),
        "C:\\CashControl\\app.exe"
    );
}
