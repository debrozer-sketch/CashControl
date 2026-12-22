use std::collections::HashMap;
use std::path::Path;
use serde::{Deserialize, Serialize};

use cc_crypto::signing::{sha256_file_hex, sha256_hex, verify_ed25519_b64};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ModuleEntry {
    pub version: String,
    pub target: String,
    pub sha256: String,
    pub size: u64,
    pub hot_reload: bool,
    pub url: String,
}

fn default_channel() -> String {
    "internal".into()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UpdateManifest {
    pub release_id: String,
    pub version: String,
    #[serde(default)]
    pub changelog: String,
    #[serde(default = "default_channel")]
    pub channel: String,
    pub modules: HashMap<String, ModuleEntry>,
}

/// Публичный ключ Ed25519 (base64, 32 байта), которым подписаны manifest.json / catalog.json.
/// Подписи лежат рядом: manifest.json.sig / catalog.json.sig (base64, сырые байты файла).
pub const UPDATE_SIGNING_PUBLIC_KEY_B64: &str = "nE57qR+JZfJhyM4OtQlq2/xrZo4oHnJsBj+Rb6dfjOE=";

fn configured_pubkey() -> Option<String> {
    if !UPDATE_SIGNING_PUBLIC_KEY_B64.is_empty() {
        return Some(UPDATE_SIGNING_PUBLIC_KEY_B64.to_string());
    }
    #[cfg(debug_assertions)]
    {
        if let Ok(k) = std::env::var("CC_UPDATE_PUBKEY") {
            let k = k.trim().to_string();
            if !k.is_empty() {
                return Some(k);
            }
        }
    }
    None
}

fn expected_channel() -> &'static str {
    if cfg!(feature = "public") {
        "public"
    } else {
        "internal"
    }
}

use cc_kernel::update::{
    is_downgrade, join_source as kernel_join_source,
    resolve_item_url as kernel_resolve_item_url, SafeRelPath, Version,
};

fn version_is_downgrade(manifest_version: &str) -> bool {
    let cur = match Version::parse(env!("CARGO_PKG_VERSION")) {
        Ok(v) => v,
        Err(_) => return true,
    };
    match Version::parse(manifest_version) {
        Ok(next) => is_downgrade(&cur, &next),
        Err(_) => true,
    }
}

/// Проверяет подпись сырых байтов JSON-документа по парному файлу `<url>.sig`.
fn verify_signed_document_with_key(
    raw: &[u8],
    doc_url: &str,
    what: &str,
    pubkey_override: Option<&str>,
) -> Result<(), String> {
    let pubkey = match pubkey_override {
        Some(k) if !k.trim().is_empty() => k.trim().to_string(),
        _ => {
            return Err(format!(
                "{what}: подпись обновлений не настроена (ключ отсутствует в сборке)"
            ))
        }
    };
    let sig_url = format!("{doc_url}.sig");
    let sig_raw = fetch_bytes(&sig_url)
        .map_err(|e| format!("{what}: не удалось загрузить подпись ({sig_url}): {e}"))?;
    let sig_b64 = String::from_utf8_lossy(&sig_raw);
    verify_ed25519_b64(&pubkey, raw, &sig_b64)
        .map_err(|e| format!("{what}: подпись не прошла проверку: {e}"))
}

#[derive(Serialize, Clone, Debug)]
pub struct AppliedModuleDto {
    pub id: String,
    pub target: String,
    pub version: String,
    pub status: String, // "updated" | "pending" | "core_restart"
}

#[derive(Serialize, Clone, Debug)]
pub struct AutoUpdateOutcome {
    pub release_id: String,
    pub version: String,
    pub changelog: String,
    pub applied: Vec<AppliedModuleDto>,
    pub show_notice: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CatalogItem {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub install_path: String,
    pub sha256: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CatalogIndex {
    pub items: Vec<CatalogItem>,
}

#[derive(Serialize, Clone, Debug)]
pub struct CatalogItemView {
    pub item: CatalogItem,
    pub installed: bool,
    pub update_available: bool,
}

pub fn fetch_bytes(source: &str) -> Result<Vec<u8>, String> {
    let mut s = source.trim().to_string();
    if s.starts_with('\\') && !s.starts_with("\\\\") {
        s.insert(0, '\\');
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        let tmp = std::env::temp_dir().join(format!("cc_dl_{}.tmp", std::process::id()));
        let mut cmd = std::process::Command::new("curl.exe");
        cmd.args(["-fsSL", "--connect-timeout", "5", "-m", "60", "-o"])
            .arg(&tmp)
            .arg(s);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let status = cmd.status().map_err(|e| format!("curl: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Ошибка загрузки ({status})"));
        }
        let data = std::fs::read(&tmp).map_err(|e| format!("Ошибка чтения: {e}"))?;
        let _ = std::fs::remove_file(&tmp);
        return Ok(data);
    }
    std::fs::read(Path::new(&s)).map_err(|e| format!("Не удалось прочитать {s}: {e}"))
}

pub fn join_source(base: &str, rel: &str) -> String {
    kernel_join_source(base, rel).unwrap_or_default()
}

fn resolve_item_url(base: &str, url: &str) -> String {
    kernel_resolve_item_url(base, url).unwrap_or_default()
}

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & 0x0400) != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn safe_join_under(root: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    let parsed = SafeRelPath::parse(rel).map_err(|e| format!("{e}: {rel}"))?;
    match std::fs::symlink_metadata(root) {
        Ok(meta) if is_reparse_point(&meta) => {
            return Err(format!("корневой путь является reparse point: {}", root.display()));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("не удалось проверить корень {}: {e}", root.display())),
    }
    let mut out = root.to_path_buf();
    for seg in parsed.segments() {
        out.push(seg);
        match std::fs::symlink_metadata(&out) {
            Ok(meta) if is_reparse_point(&meta) => {
                return Err(format!("путь содержит символическую ссылку/reparse point: {rel}"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("не удалось проверить {}: {e}", out.display())),
        }
    }
    Ok(out)
}

pub fn apply_pending_modules(app_root: &Path, data_dir: &Path) {
    let old_exe = app_root.join("CashControl.exe.old");
    if old_exe.is_file() {
        let _ = std::fs::remove_file(&old_exe);
    }
    let pending_dir = data_dir.join("updates").join("pending");
    let Ok(entries) = std::fs::read_dir(&pending_dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
        let dst = if name.starts_with("cc-") {
            app_root.join("bin").join(name)
        } else {
            continue;
        };
        if let Ok(bytes) = std::fs::read(&path) {
            if std::fs::write(&dst, &bytes).is_ok() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

pub fn apply_hot_updates(source_url: &str, app_root: &Path, data_dir: &Path) -> Result<AutoUpdateOutcome, String> {
    apply_hot_updates_with_key(source_url, app_root, data_dir, configured_pubkey().as_deref())
}

pub fn apply_hot_updates_with_key(
    source_url: &str,
    app_root: &Path,
    data_dir: &Path,
    pubkey_override: Option<&str>,
) -> Result<AutoUpdateOutcome, String> {
    let manifest_url = if source_url.trim().ends_with(".json") {
        source_url.trim().to_string()
    } else {
        join_source(source_url, "manifest.json")
    };
    let raw = fetch_bytes(&manifest_url)?;
    verify_signed_document_with_key(&raw, &manifest_url, "manifest.json", pubkey_override)?;
    let manifest: UpdateManifest = serde_json::from_slice(&raw)
        .map_err(|e| format!("Ошибка разбора manifest.json: {e}"))?;

    if manifest.channel.trim() != expected_channel() {
        return Err(format!(
            "Канал манифеста «{}» не совпадает с каналом сборки «{}»",
            manifest.channel.trim(),
            expected_channel()
        ));
    }
    if version_is_downgrade(&manifest.version) {
        return Err(format!(
            "Отказ от понижения версии: текущая {} > предложенная {}",
            env!("CARGO_PKG_VERSION"),
            manifest.version
        ));
    }

    let mut applied = Vec::new();
    let pending_dir = data_dir.join("updates").join("pending");

    for (id, m) in &manifest.modules {
        let target_path = safe_join_under(app_root, &m.target)?;
        let local_hash = std::fs::metadata(&target_path)
            .ok()
            .and_then(|_| sha256_file_hex(&target_path).ok());
        if local_hash.as_deref() == Some(m.sha256.as_str()) {
            continue;
        }
        let file_url = resolve_item_url(&manifest_url, &m.url);
        let bytes = fetch_bytes(&file_url)?;
        if sha256_hex(&bytes) != m.sha256 {
            return Err(format!("Не совпал SHA-256 для модуля {id}"));
        }

        if !m.hot_reload {
            let old_exe = target_path.with_extension("exe.old");
            let _ = std::fs::remove_file(&old_exe);
            if target_path.exists() {
                let _ = std::fs::rename(&target_path, &old_exe);
            }
            std::fs::write(&target_path, &bytes)
                .map_err(|e| format!("Не удалось записать {}: {e}", m.target))?;
            applied.push(AppliedModuleDto {
                id: id.clone(),
                target: m.target.clone(),
                version: m.version.clone(),
                status: "core_restart".into(),
            });
            continue;
        }

        if let Some(parent) = target_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if target_path.exists() {
            let _ = std::fs::copy(&target_path, target_path.with_extension("bak"));
        }
        match std::fs::write(&target_path, &bytes) {
            Ok(_) => applied.push(AppliedModuleDto {
                id: id.clone(),
                target: m.target.clone(),
                version: m.version.clone(),
                status: "updated".into(),
            }),
            Err(_) => {
                let _ = std::fs::create_dir_all(&pending_dir);
                let _ = std::fs::write(pending_dir.join(target_path.file_name().unwrap_or_default()), &bytes);
                applied.push(AppliedModuleDto {
                    id: id.clone(),
                    target: m.target.clone(),
                    version: m.version.clone(),
                    status: "pending".into(),
                });
            }
        }
    }

    let seen_file = data_dir.join("seen_update.txt");
    let already_seen = std::fs::read_to_string(&seen_file)
        .map(|s| s.trim() == manifest.release_id.trim())
        .unwrap_or(false);
    let show_notice = !applied.is_empty() && !already_seen;
    if show_notice {
        let _ = std::fs::write(&seen_file, manifest.release_id.trim());
    }

    Ok(AutoUpdateOutcome {
        release_id: manifest.release_id,
        version: manifest.version,
        changelog: manifest.changelog,
        applied,
        show_notice,
    })
}

pub fn list_catalog(catalog_url: &str, app_root: &Path) -> Result<Vec<CatalogItemView>, String> {
    let url = if catalog_url.trim().ends_with(".json") {
        catalog_url.trim().to_string()
    } else {
        join_source(catalog_url, "catalog.json")
    };
    let (raw, used_url) = match fetch_bytes(&url) {
        Ok(v) => (v, url.clone()),
        Err(e) => {
            let fallback = url.rfind(['/', '\\'])
                .map(|pos| format!("{}/catalog.json", &url[..pos]))
                .unwrap_or_else(|| "catalog.json".into());
            let v = fetch_bytes(&fallback).map_err(|_| e)?;
            (v, fallback)
        }
    };
    verify_signed_document_with_key(&raw, &used_url, "catalog.json", configured_pubkey().as_deref())?;
    let idx: CatalogIndex = serde_json::from_slice(&raw)
        .map_err(|e| format!("Ошибка разбора catalog.json: {e}"))?;

    let mut out = Vec::new();
    for item in idx.items {
        let local_path = safe_join_under(app_root, &item.install_path)?;
        let local_hash = std::fs::metadata(&local_path)
            .ok()
            .and_then(|_| sha256_file_hex(&local_path).ok());
        let installed = local_hash.is_some();
        let update_available = local_hash.as_deref().map(|h| h != item.sha256).unwrap_or(false);
        out.push(CatalogItemView {
            item,
            installed,
            update_available,
        });
    }
    Ok(out)
}

pub fn preview_catalog_item(catalog_base: &str, url: &str) -> Result<String, String> {
    let full = resolve_item_url(catalog_base, url);
    let bytes = fetch_bytes(&full)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

pub fn install_catalog_item(item: &CatalogItem, catalog_base: &str, app_root: &Path) -> Result<String, String> {
    // Хеш обязателен: пустое поле не отключает проверку (проверяем до загрузки).
    let expected = item.sha256.trim().to_ascii_lowercase();
    if expected.is_empty() {
        return Err("В записи каталога отсутствует SHA-256".into());
    }
    let full = resolve_item_url(catalog_base, &item.url);
    let bytes = fetch_bytes(&full)?;
    if sha256_hex(&bytes) != expected {
        return Err("Ошибка проверки SHA-256 расширения".into());
    }
    let dst = safe_join_under(app_root, &item.install_path)?;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(&dst, &bytes).map_err(|e| format!("Ошибка записи: {e}"))?;
    Ok(format!("Установлено: {}", item.name))
}

pub fn remove_catalog_item(install_path: &str, app_root: &Path) -> Result<String, String> {
    let dst = safe_join_under(app_root, install_path)?;
    if dst.is_file() {
        std::fs::remove_file(&dst).map_err(|e| e.to_string())?;
    }
    Ok("Удалено".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_crypto::signing::{generate_ed25519_keypair_b64, sign_ed25519_b64};
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("cc4_updater_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn sha256_matches_reference() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn safe_join_rejects_escape_and_empty() {
        let root = Path::new("C:/app");
        assert!(safe_join_under(root, "../secret.txt").is_err());
        assert!(safe_join_under(root, "C:/secret.txt").is_err());
        assert!(safe_join_under(root, "").is_err());
        assert!(safe_join_under(root, "bin/cc.exe").is_ok());
    }

    #[test]
    fn install_catalog_item_requires_sha256() {
        let app_root = temp_dir("sha_req");
        let item = CatalogItem {
            id: "t1".into(),
            kind: "snippet".into(),
            name: "bad".into(),
            description: String::new(),
            author: String::new(),
            version: "1.0".into(),
            tags: vec![],
            url: "http://localhost/x.bin".into(),
            sha256: "  ".into(),
            install_path: "extensions/x.bin".into(),
        };
        let err = install_catalog_item(&item, "", &app_root).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        let _ = std::fs::remove_dir_all(&app_root);
    }

    #[test]
    fn version_downgrade_detected() {
        assert!(version_is_downgrade("3.9.9"));
        assert!(!version_is_downgrade(env!("CARGO_PKG_VERSION")));
        assert!(!version_is_downgrade("5.0.0"));
        assert!(version_is_downgrade("4.0.0-rc1"));
    }

    #[test]
    fn regress_safe_join_rejects_ads_and_reserved() {
        let root = Path::new("C:/app");
        assert!(safe_join_under(root, "bin/cc.exe:hidden").is_err());
        assert!(safe_join_under(root, "CON").is_err());
        assert!(safe_join_under(root, "bin/app.exe.").is_err());
    }

    #[test]
    fn regress_version_metadata_and_prerelease() {
        let cur = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        let core = format!("{}.{}.{}", cur.major, cur.minor, cur.patch);
        assert!(!version_is_downgrade(&format!("{core}+build1")));
        assert!(version_is_downgrade(&format!("{core}-rc2")));
    }

    fn write_signed_manifest(
        src: &Path,
        manifest: &UpdateManifest,
        priv_b64: &str,
    ) -> String {
        let raw = serde_json::to_vec_pretty(manifest).unwrap();
        std::fs::write(src.join("manifest.json"), &raw).unwrap();
        let sig = sign_ed25519_b64(priv_b64, &raw).unwrap();
        std::fs::write(src.join("manifest.json.sig"), sig).unwrap();
        src.to_string_lossy().to_string()
    }

    fn smoke_manifest(body: &[u8]) -> UpdateManifest {
        UpdateManifest {
            release_id: "smoke-1".into(),
            version: "9.9.9".into(),
            changelog: "smoke changelog".into(),
            channel: "internal".into(),
            modules: HashMap::from([(
                "smoke".into(),
                ModuleEntry {
                    version: "9.9.9".into(),
                    target: "updates/payload.txt".into(),
                    sha256: sha256_hex(body),
                    size: body.len() as u64,
                    hot_reload: true,
                    url: "payload.txt".into(),
                },
            )]),
        }
    }

    #[test]
    fn hot_update_applies_once() {
        let src = temp_dir("src");
        let app = temp_dir("app");
        let data = temp_dir("data");
        let body = b"hello update";
        std::fs::write(src.join("payload.txt"), body).unwrap();
        let (priv_b64, _) = generate_ed25519_keypair_b64();
        let manifest = smoke_manifest(body);
        let source = write_signed_manifest(&src, &manifest, &priv_b64);

        let first = apply_hot_updates_with_key(&source, &app, &data, Some("__TESTKEY__")).unwrap_err();
        // Неверный ключ — отказ.
        assert!(first.contains("подпись"));

        let first = apply_hot_updates_with_key(
            &source,
            &app,
            &data,
            Some(&pubkey_of(&priv_b64)),
        )
        .unwrap();
        assert_eq!(first.applied.len(), 1);
        assert_eq!(first.applied[0].status, "updated");
        assert_eq!(std::fs::read(app.join("updates/payload.txt")).unwrap(), body);
        assert!(first.show_notice);

        let second = apply_hot_updates_with_key(
            &source,
            &app,
            &data,
            Some(&pubkey_of(&priv_b64)),
        )
        .unwrap();
        assert!(second.applied.is_empty());
        assert!(!second.show_notice);

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_dir_all(&data);
    }

    fn pubkey_of(priv_b64: &str) -> String {
        cc_crypto::signing::public_from_private_b64(priv_b64).unwrap()
    }

    #[test]
    fn tampered_manifest_rejected() {
        let src = temp_dir("src_t");
        let app = temp_dir("app_t");
        let data = temp_dir("data_t");
        let body = b"payload";
        std::fs::write(src.join("payload.txt"), body).unwrap();
        let (priv_b64, _) = generate_ed25519_keypair_b64();
        let manifest = smoke_manifest(body);
        let source = write_signed_manifest(&src, &manifest, &priv_b64);
        let pk = pubkey_of(&priv_b64);

        // Подмена одного символа без переподписи.
        let mut raw = std::fs::read(src.join("manifest.json")).unwrap();
        let pos = raw.iter().position(|&b| b == b'9').unwrap();
        raw[pos] = b'8';
        std::fs::write(src.join("manifest.json"), &raw).unwrap();

        let err = apply_hot_updates_with_key(&source, &app, &data, Some(&pk)).unwrap_err();
        assert!(err.contains("подпись не прошла проверку"));

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn missing_sig_rejected() {
        let src = temp_dir("src_ns");
        let app = temp_dir("app_ns");
        let data = temp_dir("data_ns");
        let body = b"payload";
        std::fs::write(src.join("payload.txt"), body).unwrap();
        let (priv_b64, _) = generate_ed25519_keypair_b64();
        let manifest = smoke_manifest(body);
        let raw = serde_json::to_vec_pretty(&manifest).unwrap();
        std::fs::write(src.join("manifest.json"), &raw).unwrap(); // без .sig
        let source = src.to_string_lossy().to_string();
        let pk = pubkey_of(&priv_b64);

        let err = apply_hot_updates_with_key(&source, &app, &data, Some(&pk)).unwrap_err();
        assert!(err.contains("не удалось загрузить подпись"));

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn wrong_channel_rejected() {
        let src = temp_dir("src_ch");
        let app = temp_dir("app_ch");
        let data = temp_dir("data_ch");
        let body = b"payload";
        std::fs::write(src.join("payload.txt"), body).unwrap();
        let (priv_b64, _) = generate_ed25519_keypair_b64();
        let mut manifest = smoke_manifest(body);
        manifest.channel = if cfg!(feature = "public") { "internal".into() } else { "public".into() };
        let source = write_signed_manifest(&src, &manifest, &priv_b64);
        let pk = pubkey_of(&priv_b64);

        let err = apply_hot_updates_with_key(&source, &app, &data, Some(&pk)).unwrap_err();
        assert!(err.contains("Канал"));

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_dir_all(&data);
    }
}
