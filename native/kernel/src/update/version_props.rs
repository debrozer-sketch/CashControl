use proptest::prelude::*;

use super::version::{is_downgrade, Version, VersionError};

fn version_strategy() -> impl Strategy<Value = Version> {
    (
        0u64..10,
        0u64..10,
        0u64..10,
        proptest::collection::vec(
            prop_oneof![
                Just("rc1".to_string()),
                Just("alpha".to_string()),
                Just("1".to_string()),
                Just("2".to_string())
            ],
            0..3,
        ),
    )
        .prop_map(|(major, minor, patch, pre)| {
            let mut s = format!("{major}.{minor}.{patch}");
            if !pre.is_empty() {
                s.push('-');
                s.push_str(&pre.join("."));
            }
            Version::parse(&s).unwrap()
        })
}

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = Version::parse(&s);
    }

    #[test]
    fn prop_roundtrip(v in version_strategy()) {
        let s = v.to_string();
        let back = Version::parse(&s).unwrap();
        prop_assert_eq!(&back, &v);
        prop_assert_eq!(&back.to_string(), &s);
    }

    #[test]
    fn prop_order_antisymmetric(a in version_strategy(), b in version_strategy()) {
        prop_assert_eq!(a.cmp(&b).reverse(), b.cmp(&a));
        prop_assert!(a <= b || b <= a);
    }

    #[test]
    fn prop_order_transitive(a in version_strategy(), b in version_strategy(), c in version_strategy()) {
        if a <= b && b <= c {
            prop_assert!(a <= c);
        }
    }

    #[test]
    fn prop_downgrade_matches_order(cur in version_strategy(), next in version_strategy()) {
        prop_assert_eq!(is_downgrade(&cur, &next), next < cur);
    }
}

#[test]
fn regress_build_metadata_is_ignored() {
    let a = Version::parse("4.2+build1").unwrap();
    let b = Version::parse("4.2.0").unwrap();
    assert_eq!(a, b);
    assert!(!is_downgrade(&Version::parse("4.1.0").unwrap(), &a));
    assert_eq!(a.to_string(), "4.2.0+build1");
}

#[test]
fn regress_prerelease_order() {
    let rc1 = Version::parse("4.1.0-rc1").unwrap();
    let rc2 = Version::parse("4.1.0-rc2").unwrap();
    let rel = Version::parse("4.1.0").unwrap();
    assert!(rc1 < rc2);
    assert!(rc2 < rel);
    assert!(is_downgrade(&rc2, &rc1));
    assert!(is_downgrade(&rel, &rc2));
}

#[test]
fn regress_garbage_is_error() {
    assert!(matches!(Version::parse(""), Err(VersionError::Empty)));
    assert!(matches!(Version::parse("v4.1.0"), Err(VersionError::BadNumber(_))));
    assert!(matches!(Version::parse("1.2.3.4"), Err(VersionError::TooManyComponents)));
    assert!(matches!(Version::parse("4.0.0-01"), Err(VersionError::BadPrerelease(_))));
}

#[test]
fn regress_alphanumeric_prerelease_with_leading_zero_is_valid() {
    let rc01 = Version::parse("4.0.0-rc01").unwrap();
    assert_eq!(rc01.to_string(), "4.0.0-rc01");
    assert_eq!(Version::parse(&rc01.to_string()).unwrap(), rc01);
    let rc1 = Version::parse("4.0.0-rc1").unwrap();
    let rel = Version::parse("4.0.0").unwrap();
    assert!(rc01 < rel);
    assert!(rc1 < rel);
}

#[test]
fn regress_missing_components_are_zero() {
    let v = Version::parse("4.1").unwrap();
    assert_eq!(v, Version::parse("4.1.0").unwrap());
    assert_eq!(v.to_string(), "4.1.0");
}

#[test]
fn regress_error_display_texts() {
    assert_eq!(VersionError::Empty.to_string(), "пустая версия");
    assert_eq!(
        VersionError::TooManyComponents.to_string(),
        "больше трёх числовых компонентов"
    );
    assert_eq!(
        VersionError::BadNumber("x".into()).to_string(),
        "некорректный номер: x"
    );
    assert_eq!(
        VersionError::BadPrerelease("x".into()).to_string(),
        "некорректный prerelease: x"
    );
    assert_eq!(
        VersionError::BadBuild("x".into()).to_string(),
        "некорректный build: x"
    );
}

#[test]
fn regress_ids_edge_cases() {
    assert_eq!(Version::parse("1.0.0-"), Err(VersionError::BadPrerelease(String::new())));
    assert_eq!(Version::parse("1.0.0+"), Err(VersionError::BadBuild(String::new())));
    assert_eq!(
        Version::parse("1.0.0-a_b"),
        Err(VersionError::BadPrerelease("a_b".into()))
    );
    assert_eq!(
        Version::parse("1.0.0+a_b"),
        Err(VersionError::BadBuild("a_b".into()))
    );
    assert_eq!(
        Version::parse("1.0.0-a..b"),
        Err(VersionError::BadPrerelease(String::new()))
    );
    assert_eq!(
        Version::parse("1.0.0-01"),
        Err(VersionError::BadPrerelease("01".into()))
    );
    assert_eq!(
        Version::parse("1.0.0-00"),
        Err(VersionError::BadPrerelease("00".into()))
    );
    assert!(Version::parse("1.0.0-a-b").is_ok());
    assert!(Version::parse("1.0.0-0a").is_ok());
    assert!(Version::parse("1.0.0-0").is_ok());
    assert!(Version::parse("1.0.0-10").is_ok());
}

#[test]
fn regress_equality_and_order_edges() {
    let a = Version::parse("1.0.0").unwrap();
    let b = Version::parse("1.0.1").unwrap();
    assert_ne!(a, b);
    assert_ne!(
        Version::parse("1.0.0-alpha").unwrap(),
        Version::parse("1.0.0-beta").unwrap()
    );
    assert!(Version::parse("1.0.0-aaa").unwrap() < Version::parse("1.0.0-zz").unwrap());
    assert!(!is_downgrade(&a, &a));
}
