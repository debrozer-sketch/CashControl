use proptest::prelude::*;

use super::url::{join_source, resolve_item_url, UrlError};

fn bounded_string() -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=64).prop_map(|v| v.into_iter().collect())
}

proptest! {
    #[test]
    fn prop_join_source_never_panics(base in bounded_string(), rel in bounded_string()) {
        let _ = join_source(&base, &rel);
    }

    #[test]
    fn prop_resolve_item_url_never_panics(base in bounded_string(), url in bounded_string()) {
        let _ = resolve_item_url(&base, &url);
    }

    #[test]
    fn prop_join_source_rejects_absolute(
        base in bounded_string(),
        prefix in prop_oneof![Just("/"), Just("\\"), Just("C:"), Just("z:")],
        tail in bounded_string(),
    ) {
        let rel = format!("{prefix}{tail}");
        prop_assert_eq!(join_source(&base, &rel), Err(UrlError::AbsoluteRel));
    }

    #[test]
    fn prop_resolve_item_url_rejects_unc(
        base in bounded_string(),
        prefix in prop_oneof![Just("\\\\"), Just("//")],
        tail in bounded_string(),
    ) {
        let url = format!("{prefix}{tail}");
        prop_assert_eq!(resolve_item_url(&base, &url), Err(UrlError::Unc));
    }

    #[test]
    fn prop_resolve_item_url_rejects_unsupported_scheme(
        base in bounded_string(),
        prefix in prop_oneof![
            Just("file://"),
            Just("ftp://"),
            Just("data:"),
            Just("javascript:")
        ],
        tail in bounded_string(),
    ) {
        let url = format!("{prefix}{tail}");
        prop_assert_eq!(resolve_item_url(&base, &url), Err(UrlError::UnsupportedScheme));
    }

    #[test]
    fn prop_resolve_item_url_rejects_https_downgrade(
        tail in bounded_string(),
    ) {
        let url = format!("http://{tail}");
        prop_assert_eq!(
            resolve_item_url("https://ex.com/upd/manifest.json", &url),
            Err(UrlError::HttpDowngrade)
        );
    }

    #[test]
    fn prop_resolve_item_url_accepts_http_and_https(
        base in bounded_string(),
        prefix in prop_oneof![Just("http://"), Just("https://")],
        tail in bounded_string(),
    ) {
        prop_assume!(!base.trim().starts_with("https://") || !prefix.starts_with("http://"));
        let url = format!("{prefix}{tail}");
        prop_assert_eq!(resolve_item_url(&base, &url), Ok(url.trim().to_string()));
    }
}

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
    assert_eq!(join_source("dir", "file.txt").unwrap(), "dir/file.txt");
    assert_eq!(
        resolve_item_url("https://ex.com/dir", "foo+bar-baz.qux:rest"),
        Err(UrlError::UnsupportedScheme)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/dir", "a1+b-c.d:x"),
        Err(UrlError::UnsupportedScheme)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/dir", "1:rest").unwrap(),
        "https://ex.com/dir/1:rest"
    );
    assert_eq!(
        resolve_item_url("https://ex.com/dir", "foo_bar:rest").unwrap(),
        "https://ex.com/dir/foo_bar:rest"
    );
}

#[test]
fn regress_error_display_texts() {
    assert_eq!(UrlError::EmptyRel.to_string(), "пустая ссылка");
    assert_eq!(
        UrlError::AbsoluteRel.to_string(),
        "абсолютный путь в относительной ссылке"
    );
    assert_eq!(
        UrlError::UnsupportedScheme.to_string(),
        "неподдерживаемая схема ссылки"
    );
    assert_eq!(UrlError::Unc.to_string(), "UNC-путь запрещён");
    assert_eq!(
        UrlError::HttpDowngrade.to_string(),
        "запрещён переход https -> http"
    );
}
