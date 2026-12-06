#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, VecModel};

use cc_crypto::signing::{generate_ed25519_keypair_b64, public_from_private_b64, sha256_file_hex, sign_ed25519_b64};
use cc_crypto::{dpapi_protect, dpapi_unprotect};

slint::include_modules!();

const SIGNING_ENTROPY: &[u8] = b"CashControl.publisher.signing.v1";

#[derive(Serialize, Deserialize, Clone, Debug)]
struct ModuleEntry {
    version: String,
    target: String,
    sha256: String,
    size: u64,
    hot_reload: bool,
    url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct UpdateManifest {
    release_id: String,
    version: String,
    #[serde(default)]
    changelog: String,
    #[serde(default)]
    channel: String,
    modules: HashMap<String, ModuleEntry>,
}

#[derive(Serialize, Deserialize, Default)]
struct PublisherCfg {
    #[serde(default)]
    project_dir: String,
    #[serde(default)]
    server_root_dir: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    last_version: String,
    #[serde(default)]
    also_public: bool,
    #[serde(default)]
    changelog: String,
}

#[derive(Clone)]
struct CatScanned {
    kind: String,
    src: PathBuf,
    file_name: String,
    name: String,
    desc: String,
    author: String,
    version: String,
    tags: Vec<String>,
    install_path: String,
    selected: bool,
}

type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

/// Путь к приватному ключу подписи: %LOCALAPPDATA%\CashControlPublisher\signing.key
/// (DPAPI-защищённый), фолбэк — рядом с cc-publisher.exe.
fn signing_key_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        if !dir.as_os_str().is_empty() {
            return dir.join("CashControlPublisher").join("signing.key");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("publisher_signing.key")))
        .unwrap_or_else(|| PathBuf::from("publisher_signing.key"))
}

/// Загружает или создаёт пару подписи Ed25519. Возвращает (private_b64, public_b64).
fn load_or_create_signing_key(log: &LogFn) -> Result<(String, String), String> {
    let path = signing_key_path();
    if let Ok(raw) = std::fs::read(&path) {
        if let Some(bytes) = dpapi_unprotect(&raw, SIGNING_ENTROPY) {
            if let Ok(priv_b64) = String::from_utf8(bytes) {
                if let Ok(pub_b64) = public_from_private_b64(priv_b64.trim()) {
                    return Ok((priv_b64.trim().to_string(), pub_b64));
                }
            }
        }
        return Err(format!(
            "Файл ключа подписи {} повреждён (не расшифровывается DPAPI). Удалите его и запустите снова для генерации новой пары.",
            path.display()
        ));
    }
    let (priv_b64, pub_b64) = generate_ed25519_keypair_b64();
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let blob = dpapi_protect(priv_b64.as_bytes(), SIGNING_ENTROPY)
        .map_err(|e| format!("DPAPI protect: {e:?}"))?;
    std::fs::write(&path, &blob).map_err(|e| format!("{}: {e}", path.display()))?;
    log(&format!(
        ">>> Сгенерирована новая пара ключей подписи. Приватный ключ: {}\n>>> PUBLIC KEY (вставить в updater.rs): {}\n",
        path.display(),
        pub_b64
    ));
    Ok((priv_b64, pub_b64))
}

/// Подписывает файл и пишет рядом `<path>.sig` (base64).
fn sign_file_b64(priv_b64: &str, path: &Path) -> Result<String, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sig = sign_ed25519_b64(priv_b64, &raw).map_err(|e| format!("подпись {}: {e}", path.display()))?;
    let sig_path = path.with_extension(format!(
        "{}sig",
        path.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()
    ));
    std::fs::write(&sig_path, sig.as_bytes())
        .map_err(|e| format!("{}: {e}", sig_path.display()))?;
    Ok(sig)
}

fn bump_version(ver: &str) -> String {
    let v = ver.trim();
    if v.is_empty() { return "4.0.1".into(); }
    if let Some(pos) = v.rfind(|c: char| !c.is_ascii_digit()) {
        let (prefix, num_s) = v.split_at(pos + 1);
        if let Ok(n) = num_s.parse::<u64>() { return format!("{prefix}{}", n + 1); }
    } else if let Ok(n) = v.parse::<u64>() {
        return format!("{}", n + 1);
    }
    v.to_string()
}

fn fmt_size(b: u64) -> String {
    if b >= 1024 * 1024 { format!("{:.1} МБ", b as f64 / 1048576.0) }
    else { format!("{} КБ", (b / 1024).max(1)) }
}

fn cfg_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("cc_publisher.json")))
        .unwrap_or_else(|| PathBuf::from("cc_publisher.json"))
}

fn detect_project_root() -> Option<PathBuf> {
    let mut cur = std::env::current_exe().ok()?.parent()?.to_path_buf();
    for _ in 0..6 {
        if cur.join("CashControl.iss").is_file() { return Some(cur); }
        cur = cur.parent()?.to_path_buf();
    }
    None
}

fn collect_dist_files(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if p == base.join("data") || p == base.join("logs") || p == base.join("docs") || name.ends_with(".bak") || name.ends_with(".old") { continue; }
        if p.is_dir() {
            collect_dist_files(base, &p, out);
        } else if p.is_file() {
            if let Ok(rel) = p.strip_prefix(base) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        }
    }
}

fn toolchain_path() -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let gnu = PathBuf::from(&home)
        .join(".rustup\\toolchains\\stable-x86_64-pc-windows-gnu\\lib\\rustlib\\x86_64-pc-windows-gnu\\bin\\self-contained");
    let w64 = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent().and_then(|p| p.parent()).unwrap_or(Path::new("."))
        .join("tools\\w64devkit\\w64devkit\\bin");
    format!("{};{};{}", w64.display(), gnu.display(), std::env::var("PATH").unwrap_or_default())
}

fn windres_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent().and_then(|p| p.parent()).unwrap_or(Path::new("."))
        .join("tools\\w64devkit\\w64devkit\\bin\\windres.exe")
}

fn find_iscc() -> Option<PathBuf> {
    for c in ["C:\\Program Files (x86)\\Inno Setup 6\\ISCC.exe", "C:\\Program Files\\Inno Setup 6\\ISCC.exe"] {
        let p = PathBuf::from(c);
        if p.is_file() { return Some(p); }
    }
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        for name in ["iscc.exe", "ISCC.exe"] {
            let p = dir.join(name);
            if p.is_file() { return Some(p); }
        }
    }
    None
}

fn copy_dir_filtered(src: &Path, dst: &Path, skip: &[&str]) -> std::io::Result<()> {
    if !src.is_dir() { return Ok(()); }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if skip.iter().any(|x| s.eq_ignore_ascii_case(x)) || s.ends_with(".ppk") || s.ends_with(".pyc") { continue; }
        let p = entry.path();
        let to = dst.join(name);
        if p.is_dir() { copy_dir_filtered(&p, &to, skip)?; } else { std::fs::copy(p, to)?; }
    }
    Ok(())
}

fn run_cmd_logged(mut cmd: std::process::Command, label: &str, log: &LogFn) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("{label}: {e}"))?;
    let pipes: Vec<Box<dyn std::io::Read + Send>> = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ].into_iter().flatten().collect();
    let readers: Vec<_> = pipes.into_iter().map(|pipe| {
        let log = log.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) { log(&format!("{line}\n")); }
        })
    }).collect();
    let status = child.wait().map_err(|e| format!("{label}: {e}"))?;
    for r in readers { let _ = r.join(); }
    if !status.success() { return Err(format!("{label}: {status} (см. лог)")); }
    Ok(())
}

fn append_log(w: &slint::Weak<PublisherWindow>, text: &str) {
    let wc = w.clone();
    let chunk = text.to_string();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(u) = wc.upgrade() {
            let mut cur = u.get_build_log_text().to_string();
            cur.push_str(&chunk);
            if cur.len() > 60000 { cur = cur[cur.len() - 60000..].to_string(); }
            u.set_build_log_text(cur.into());
        }
    });
}

fn log_from(w: &slint::Weak<PublisherWindow>) -> LogFn {
    let w = w.clone();
    Arc::new(move |line: &str| append_log(&w, line))
}

fn metadata_from(path: &Path, bytes: &[u8]) -> (String, String, String, String, Vec<String>) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("module").to_string();
    if path.extension().and_then(|s| s.to_str()) == Some("json") {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) {
            let name = v.get("name").or_else(|| v.get("id")).and_then(|x| x.as_str()).unwrap_or(&stem).to_string();
            let desc = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let author = v.get("author").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let version = v.get("version").and_then(|x| x.as_str()).unwrap_or("1.0.0").to_string();
            let tags = v.get("tags").and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect()).unwrap_or_default();
            return (name, desc, author, version, tags);
        }
    }
    let text = String::from_utf8_lossy(bytes);
    let (mut name, mut desc, mut author, mut version, mut tags) = (stem, String::new(), String::new(), "1.0.0".to_string(), Vec::new());
    for line in text.lines().take(15) {
        if let Some(rest) = line.trim().strip_prefix("# @") {
            if let Some((k, v)) = rest.split_once(':') {
                let val = v.trim().to_string();
                match k.trim() {
                    "name" => name = val, "desc" => desc = val, "author" => author = val,
                    "version" => version = val,
                    "tags" => tags = val.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
                    _ => {}
                }
            }
        }
    }
    (name, desc, author, version, tags)
}

fn prepare_dist(root: &Path) -> Result<(), String> {
    let dist = root.join("dist/CashControl");
    if dist.exists() { let _ = std::fs::remove_dir_all(&dist); }
    std::fs::create_dir_all(dist.join("bin")).map_err(|e| e.to_string())?;
    let tauri_rel = root.join("tauri-ui/src-tauri/target/release");
    let nat_rel = root.join("native/target/release");
    let copies = [
        (tauri_rel.join("cashcontrol-tauri.exe"), dist.join("CashControl.exe")),
        (tauri_rel.join("WebView2Loader.dll"), dist.join("WebView2Loader.dll")),
        (tauri_rel.join("WebView2Loader.dll"), dist.join("bin/WebView2Loader.dll")),
        (tauri_rel.join("cc-dbui.exe"), dist.join("bin/cc-dbui.exe")),
        (nat_rel.join("cc-termui.exe"), dist.join("bin/cc-termui.exe")),
        (nat_rel.join("cc-files.exe"), dist.join("bin/cc-files.exe")),
        (root.join("version.txt"), dist.join("version.txt")),
        (root.join("version.txt"), dist.join("bin/version.txt")),
        (root.join("icon.ico"), dist.join("icon.ico")),
        (root.join("icon.ico"), dist.join("bin/icon.ico")),
        (root.join("LICENSE"), dist.join("bin/LICENSE")),
    ];
    for (from, to) in copies {
        if from.is_file() { std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?; }
    }
    let bundled = root.join("tauri-ui/src-tauri/collectors");
    copy_dir_filtered(&bundled.join("internal"), &dist.join("collectors"), &[]).map_err(|e| e.to_string())?;
    copy_dir_filtered(&bundled.join("public"), &dist.join("collectors"), &[]).map_err(|e| e.to_string())?;
    for dir in ["collectors", "commands", "cash_types", "soft"] {
        copy_dir_filtered(&root.join(dir), &dist.join(dir), &["SshHostKeys", "Sessions", "Proxies", "kitty.ini", "PUTTY.RND", "reinstall"]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn refresh_modules(ui: &PublisherWindow, dist: &Path, upd: &Path) {
    let old: Option<UpdateManifest> = std::fs::read_to_string(upd.join("manifest.json"))
        .ok().and_then(|s| serde_json::from_str(&s).ok());
    let mut files = Vec::new();
    collect_dist_files(dist, dist, &mut files);
    let mut rows = Vec::new();
    for (rel, path) in files {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let hash = sha256_file_hex(&path).unwrap_or_default();
        let status = match old.as_ref().and_then(|m| m.modules.get(&rel)).map(|e| e.sha256.as_str()) {
            None => "НОВЫЙ", Some(h) if h != hash => "ИЗМЕНЁН", _ => "Без изменений",
        };
        let hot = rel != "CashControl.exe" && rel != "WebView2Loader.dll";
        rows.push(PubModRow {
            target: rel.as_str().into(), status: status.into(),
            size_text: fmt_size(size).into(), hot_reload: hot,
        });
    }
    ui.set_modules(ModelRc::new(VecModel::from(rows)));
}

fn refresh_catalog(ui: &PublisherWindow, list: &[CatScanned]) {
    let rows: Vec<PubCatRow> = list.iter().map(|m| PubCatRow {
        kind: m.kind.as_str().into(), name: m.name.as_str().into(),
        version: m.version.as_str().into(), desc: m.desc.as_str().into(), selected: m.selected,
    }).collect();
    ui.set_catalog_items(ModelRc::new(VecModel::from(rows)));
}

fn scan_catalog(root: &Path) -> Vec<CatScanned> {
    let mut out = Vec::new();
    let dist = root.join("dist/CashControl");
    let sources = [
        ("collectors", dist.join("collectors"), "collectors"),
        ("commands", dist.join("commands"), "commands"),
        ("cash_types", dist.join("cash_types"), "cash_types"),
        ("themes", root.join("data/themes"), "data/themes"),
    ];
    for (kind, dir, install_prefix) in sources {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_file() { continue; }
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
            if !matches!(ext, "toml" | "json" | "py" | "sh") { continue; }
            let Ok(bytes) = std::fs::read(&p) else { continue };
            let file_name = e.file_name().to_string_lossy().to_string();
            let install_path = format!("{install_prefix}/{file_name}");
            let (name, desc, author, version, tags) = metadata_from(&p, &bytes);
            out.push(CatScanned {
                kind: kind.into(), src: p, file_name, name, desc, author, version, tags,
                install_path,
                selected: true,
            });
        }
    }
    out
}

fn refresh_history(ui: &PublisherWindow, upd: &Path) {
    let dir = upd.join("history");
    let mut entries: Vec<(PathBuf, std::fs::Metadata)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                let m = e.path().join("manifest.json");
                if let Ok(md) = m.metadata() { entries.push((m, md)); }
            }
        }
    }
    entries.sort_by_key(|(_, md)| md.modified().ok());
    entries.reverse();
    let mut rows = Vec::new();
    for (path, _) in entries {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(m) = serde_json::from_str::<UpdateManifest>(&raw) {
                rows.push(PubHistRow {
                    release_id: m.release_id.as_str().into(), version: m.version.as_str().into(),
                    modules_count: m.modules.len() as i32, changelog: m.changelog.as_str().into(),
                });
            }
        }
    }
    ui.set_history_items(ModelRc::new(VecModel::from(rows)));
}

fn main() {
    // CLI-режим: cc-publisher --genkey — сгенерировать/показать ключ подписи и выйти.
    if std::env::args().any(|a| a == "--genkey") {
        let log: LogFn = Arc::new(|line: &str| print!("{line}"));
        match load_or_create_signing_key(&log) {
            Ok((_, pub_b64)) => {
                println!("PUBLIC KEY (вставить в updater.rs UPDATE_SIGNING_PUBLIC_KEY_B64):");
                println!("{pub_b64}");
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let ui = PublisherWindow::new().expect("publisher ui");
    if let Ok(raw) = std::fs::read_to_string(cfg_path()) {
        if let Ok(c) = serde_json::from_str::<PublisherCfg>(&raw) {
            ui.set_project_dir(c.project_dir.as_str().into());
            ui.set_server_root_dir(c.server_root_dir.as_str().into());
            ui.set_base_url(c.base_url.as_str().into());
            ui.set_also_public(c.also_public);
            ui.set_changelog_text(c.changelog.as_str().into());
            if !c.last_version.is_empty() { ui.set_version_text(bump_version(&c.last_version).into()); }
        }
    }
    if ui.get_server_root_dir().is_empty() {
        let legacy: serde_json::Value = std::fs::read_to_string(cfg_path())
            .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let pub_dir = legacy.get("publish_dir").and_then(|v| v.as_str()).unwrap_or("");
        let server = if pub_dir.ends_with("upd") || pub_dir.ends_with("upd\\") || pub_dir.ends_with("upd/") {
            Path::new(pub_dir).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
        } else { pub_dir.to_string() };
        let server = if server.is_empty() { legacy.get("installer_out_dir").and_then(|v| v.as_str()).unwrap_or("").to_string() } else { server };
        if !server.is_empty() { ui.set_server_root_dir(server.as_str().into()); }
    }
    if ui.get_project_dir().is_empty() {
        if let Some(root) = detect_project_root() { ui.set_project_dir(root.to_string_lossy().as_ref().into()); }
    }
    save_cfg(&ui);

    let cat_state: Arc<Mutex<Vec<CatScanned>>> = Arc::new(Mutex::new(Vec::new()));

    {
        let w = ui.as_weak();
        ui.on_browse_project(move || {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                if let Some(u) = w.upgrade() { u.set_project_dir(p.to_string_lossy().as_ref().into()); save_cfg(&u); }
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_browse_server_root(move || {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                if let Some(u) = w.upgrade() { u.set_server_root_dir(p.to_string_lossy().as_ref().into()); save_cfg(&u); }
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_scan_clicked(move || {
            let Some(u) = w.upgrade() else { return };
            let root = PathBuf::from(u.get_project_dir().to_string());
            let server = PathBuf::from(u.get_server_root_dir().to_string());
            if !root.is_dir() || server.as_os_str().is_empty() {
                u.set_status_text("Укажите корень проекта и сетевую папку".into());
                return;
            }
            refresh_modules(&u, &root.join("dist/CashControl"), &server.join("upd"));
            u.set_status_text("Список файлов обновлён".into());
        });
    }
    {
        let w = ui.as_weak();
        ui.on_prepare_dist(move || {
            let Some(u) = w.upgrade() else { return };
            let root = PathBuf::from(u.get_project_dir().to_string());
            let server = PathBuf::from(u.get_server_root_dir().to_string());
            if !root.is_dir() || server.as_os_str().is_empty() {
                u.set_status_text("Укажите корень проекта и сетевую папку".into());
                return;
            }
            match prepare_dist(&root) {
                Ok(_) => {
                    refresh_modules(&u, &root.join("dist/CashControl"), &server.join("upd"));
                    u.set_status_text("dist подготовлен из исходников — «Проверить diff» покажет изменения".into());
                }
                Err(e) => u.set_status_text(format!("Подготовка dist: {e}").into()),
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_build_and_publish(move || {
            let Some(u) = w.upgrade() else { return };
            let root_s = u.get_project_dir().trim().to_string();
            let server_s = u.get_server_root_dir().trim().to_string();
            let base_url = u.get_base_url().trim().to_string();
            let ver = u.get_version_text().trim().to_string();
            let changelog = u.get_changelog_text().to_string();
            let also_public = u.get_also_public();
            if root_s.is_empty() || server_s.is_empty() || ver.is_empty() {
                u.set_status_text("Укажите корень проекта, сетевую папку и версию".into());
                return;
            }
            u.set_build_busy(true);
            u.set_build_log_text("".into());
            let w_bg = w.clone();
            let path = toolchain_path();
            let wr = windres_path();

            std::thread::spawn(move || {
                let log = log_from(&w_bg);
                let set_st = |msg: &str| {
                    log(&format!(">>> {msg}\n"));
                    let m = msg.to_string();
                    let wc = w_bg.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = wc.upgrade() { ui.set_status_text(m.into()); }
                    });
                };
                let res: Result<String, String> = (|| {
                    let root = PathBuf::from(&root_s);
                    let server = PathBuf::from(&server_s);
                    let dist = root.join("dist/CashControl");
                    let upd = server.join("upd");
                    let hist = upd.join("history");
                    std::fs::write(root.join("version.txt"), &ver).map_err(|e| format!("version.txt: {e}"))?;

                    set_st("1/5 Сборка нативных утилит...");
                    let mut c1 = std::process::Command::new("cargo");
                    c1.current_dir(&root)
                        .args(["+stable-x86_64-pc-windows-gnu", "build", "--release", "--offline",
                               "-p", "cc-termui", "-p", "cc-files", "--manifest-path", "native/Cargo.toml"])
                        .env("PATH", &path).env("CC_WINDRES", &wr);
                    run_cmd_logged(c1, "native", &log)?;

                    set_st("1.5/5 Сборка фронтенда (frontend-ts)...");
                    let mut cf = std::process::Command::new("cmd");
                    cf.current_dir(&root)
                        .args(["/C", "npm --prefix tauri-ui\\frontend-ts run build"]);
                    run_cmd_logged(cf, "frontend-ts", &log)?;

                    set_st("2/5 Сборка CashControl...");
                    let mut c2 = std::process::Command::new("cargo");
                    c2.current_dir(&root)
                        .args(["+stable-x86_64-pc-windows-gnu", "build", "--release", "--offline",
                               "--manifest-path", "tauri-ui/src-tauri/Cargo.toml"])
                        .env("PATH", &path).env("CC_WINDRES", &wr);
                    run_cmd_logged(c2, "tauri-ui", &log)?;

                    set_st("3/5 Раскладка dist/CashControl...");
                    prepare_dist(&root)?;
                    let tauri_rel = root.join("tauri-ui/src-tauri/target/release");

                    let mut installers = vec![format!("CashControl-setup-{ver}.exe")];
                    set_st("4/5 Сборка инсталляторов...");
                    let inst_dir = root.join("dist/installer");
                    if let Ok(rd) = std::fs::read_dir(&inst_dir) {
                        for e in rd.flatten() {
                            let name = e.file_name().to_string_lossy().to_string();
                            if name.starts_with("CashControl") && name.contains("-setup-") && name.ends_with(".exe") {
                                let _ = std::fs::remove_file(e.path());
                            }
                        }
                    }
                    let iscc = find_iscc().ok_or_else(|| "ISCC.exe не найден".to_string())?;
                    let mut ci = std::process::Command::new(&iscc);
                    ci.current_dir(&root).arg("CashControl.iss");
                    run_cmd_logged(ci, "ISCC department", &log)?;
                    if also_public {
                        set_st("Сборка профиля public (изолированно от dist/)...");
                        let mut c3 = std::process::Command::new("cargo");
                        c3.current_dir(&root)
                            .args(["+stable-x86_64-pc-windows-gnu", "build", "--release", "--offline",
                                   "--features", "public", "--manifest-path", "tauri-ui/src-tauri/Cargo.toml"])
                            .env("PATH", &path).env("CC_WINDRES", &wr);
                        run_cmd_logged(c3, "tauri-ui public", &log)?;

                        // dist/ не трогаем: public собирается в отдельную папку.
                        let dist_pub = root.join("dist/CashControl-public");
                        if dist_pub.exists() { let _ = std::fs::remove_dir_all(&dist_pub); }
                        std::fs::create_dir_all(&dist_pub).map_err(|e| format!("dist_public: {e}"))?;
                        for entry in std::fs::read_dir(&dist).map_err(|e| format!("dist: {e}"))?.flatten() {
                            let name = entry.file_name().to_string_lossy().to_string();
                            if matches!(name.as_str(), "collectors" | "commands" | "cash_types" | "soft" | "data") {
                                continue;
                            }
                            let p = entry.path();
                            if p.is_dir() {
                                copy_dir_filtered(&p, &dist_pub.join(&name), &[]).map_err(|e| format!("{name}: {e}"))?;
                            } else {
                                std::fs::copy(&p, dist_pub.join(&name)).map_err(|e| format!("{name}: {e}"))?;
                            }
                        }
                        let _ = std::fs::copy(tauri_rel.join("cashcontrol-tauri.exe"), dist_pub.join("CashControl.exe"));
                        let _ = std::fs::create_dir_all(dist_pub.join("collectors"));
                        let _ = std::fs::create_dir_all(dist_pub.join("commands"));
                        let _ = std::fs::create_dir_all(dist_pub.join("cash_types"));
                        for (src_rel, dst_rel) in [
                            ("tauri-ui/src-tauri/collectors/_template.toml.example", "collectors/_template.toml.example"),
                            ("commands/README.md", "commands/README.md"),
                            ("cash_types/README.txt", "cash_types/README.txt"),
                        ] {
                            let src = root.join(src_rel);
                            if src.is_file() {
                                std::fs::copy(&src, dist_pub.join(dst_rel))
                                    .map_err(|e| format!("public-шаблон {src_rel}: {e}"))?;
                            }
                        }

                        let mut cp = std::process::Command::new(&iscc);
                        cp.current_dir(&root)
                            .args(["/DVariant=public", "/DSourceDir=dist\\CashControl-public", "CashControl.iss"]);
                        run_cmd_logged(cp, "ISCC public", &log)?;
                        let _ = std::fs::remove_dir_all(&dist_pub);
                        installers.push(format!("CashControl-public-setup-{ver}.exe"));
                    }

                    set_st("5/5 Заливка обновления и инсталляторов...");
                    std::fs::create_dir_all(&upd).map_err(|e| e.to_string())?;
                    let old: Option<UpdateManifest> = std::fs::read_to_string(upd.join("manifest.json"))
                        .ok().and_then(|s| serde_json::from_str(&s).ok());
                    let mut modules_map = old.as_ref().map(|m| m.modules.clone()).unwrap_or_default();
                    let mut files = Vec::new();
                    collect_dist_files(&dist, &dist, &mut files);
                    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs()).unwrap_or(0);
                    let release_id = format!("{ver}-{ts}");
                    let snap = hist.join(&release_id);
                    std::fs::create_dir_all(&snap).map_err(|e| e.to_string())?;
                    for (rel, src) in &files {
                        let size = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
                        let hash = sha256_file_hex(src).map_err(|e| format!("{rel}: {e}"))?;
                        let changed = old.as_ref().and_then(|m| m.modules.get(rel)).map(|e| e.sha256 != hash).unwrap_or(true);
                        if changed {
                            let dst = upd.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                            if let Some(p) = dst.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
                            std::fs::copy(src, &dst).map_err(|e| format!("{rel}: {e}"))?;
                            let hdst = snap.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                            if let Some(p) = hdst.parent() { let _ = std::fs::create_dir_all(p); }
                            let _ = std::fs::copy(src, &hdst);
                        }
                        let url = if base_url.is_empty() { rel.clone() } else { format!("{}/{}", base_url.trim_end_matches('/'), rel) };
                        modules_map.insert(rel.clone(), ModuleEntry {
                            version: ver.clone(), target: rel.clone(), sha256: hash, size,
                            hot_reload: rel != "CashControl.exe" && rel != "WebView2Loader.dll", url,
                        });
                    }
                    // В upd/ публикуется всегда department-сборка из dist/.
                    let channel = "internal".to_string();
                    let manifest = UpdateManifest { release_id: release_id.clone(), version: ver.clone(), changelog: changelog.clone(), channel, modules: modules_map };
                    let mjson = serde_json::to_string_pretty(&manifest).unwrap_or_default();
                    std::fs::write(upd.join("manifest.json"), &mjson).map_err(|e| e.to_string())?;
                    let (priv_b64, _) = load_or_create_signing_key(&log)?;
                    sign_file_b64(&priv_b64, &upd.join("manifest.json"))?;
                    let _ = std::fs::write(snap.join("manifest.json"), &mjson);
                    let _ = std::fs::copy(upd.join("manifest.json.sig"), snap.join("manifest.json.sig"));
                    for name in &installers {
                        let src = inst_dir.join(name);
                        if src.is_file() { std::fs::copy(&src, server.join(name)).map_err(|e| e.to_string())?; }
                    }
                    refresh_modules_weak(&w_bg, &dist, &upd);
                    refresh_history_weak(&w_bg, &upd);
                    Ok(format!("Готово! v{ver}: файлов {}, инсталляторов {}", files.len(), installers.len()))
                })();

                let wc = w_bg.clone();
                let next_ver = bump_version(&ver);
                let res2 = res;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = wc.upgrade() {
                        ui.set_build_busy(false);
                        match res2 {
                            Ok(ok) => { ui.set_status_text(ok.into()); ui.set_version_text(next_ver.into()); }
                            Err(err) => ui.set_status_text(err.into()),
                        }
                    }
                });
            });
        });
    }
    {
        let w = ui.as_weak();
        let cs = cat_state.clone();
        ui.on_toggle_cat_item(move |idx| {
            let Some(u) = w.upgrade() else { return };
            let mut list = cs.lock().unwrap();
            if let Some(m) = list.get_mut(idx as usize) { m.selected = !m.selected; }
            refresh_catalog(&u, &list);
        });
    }
    {
        let w = ui.as_weak();
        let cs = cat_state.clone();
        ui.on_scan_catalog(move || {
            let Some(u) = w.upgrade() else { return };
            let root = PathBuf::from(u.get_project_dir().to_string());
            let list = scan_catalog(&root);
            refresh_catalog(&u, &list);
            *cs.lock().unwrap() = list;
            u.set_status_text("Каталог обновлён".into());
        });
    }
    {
        let w = ui.as_weak();
        let cs = cat_state.clone();
        ui.on_publish_catalog(move || {
            let Some(u) = w.upgrade() else { return };
            let server = PathBuf::from(u.get_server_root_dir().to_string());
            let base = u.get_base_url().to_string();
            if server.as_os_str().is_empty() { u.set_status_text("Укажите сетевую папку".into()); return; }
            let upd = server.join("upd");
            let list = cs.lock().unwrap();
            let mut items = Vec::new();
            for m in list.iter().filter(|m| m.selected) {
                let src = &m.src;
                let rel = format!("{}/{}", m.kind, m.file_name);
                let dst = upd.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if let Some(p) = dst.parent() { let _ = std::fs::create_dir_all(p); }
                if let Err(e) = std::fs::copy(src, &dst) { u.set_status_text(format!("Копирование: {e}").into()); return; }
                let url = if base.trim().is_empty() { rel } else { format!("{}/{}", base.trim().trim_end_matches('/'), rel) };
                let hash = sha256_file_hex(src).unwrap_or_default();
                items.push(serde_json::json!({
                    "id": m.name, "kind": m.kind, "name": m.name, "description": m.desc,
                    "author": m.author, "version": m.version, "tags": m.tags,
                    "install_path": m.install_path, "sha256": hash, "url": url,
                }));
            }
            let body = serde_json::to_string_pretty(&serde_json::json!({ "items": items })).unwrap_or_default();
            if let Err(e) = std::fs::write(upd.join("catalog.json"), body) { u.set_status_text(format!("catalog.json: {e}").into()); return; }
            let log: LogFn = {
                let w = w.clone();
                Arc::new(move |line: &str| append_log(&w, line))
            };
            match load_or_create_signing_key(&log).and_then(|(priv_b64, _)| sign_file_b64(&priv_b64, &upd.join("catalog.json"))) {
                Ok(_) => u.set_status_text(format!("Каталог опубликован и подписан: {}", items.len()).into()),
                Err(e) => u.set_status_text(format!("Каталог записан, но подпись не удалась: {e}").into()),
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_refresh_history(move || {
            let Some(u) = w.upgrade() else { return };
            let server = PathBuf::from(u.get_server_root_dir().to_string());
            refresh_history(&u, &server.join("upd"));
        });
    }
    {
        let w = ui.as_weak();
        ui.on_rollback_release(move |release_id| {
            let Some(u) = w.upgrade() else { return };
            let upd = PathBuf::from(u.get_server_root_dir().to_string()).join("upd");
            let snap = upd.join("history").join(release_id.as_str());
            let raw = match std::fs::read_to_string(snap.join("manifest.json")) {
                Ok(v) => v, Err(e) => { u.set_status_text(format!("История: {e}").into()); return; }
            };
            if let Err(e) = std::fs::write(upd.join("manifest.json"), &raw) { u.set_status_text(format!("Откат: {e}").into()); return; }
            if snap.join("manifest.json.sig").is_file() {
                let _ = std::fs::copy(snap.join("manifest.json.sig"), upd.join("manifest.json.sig"));
            }
            for entry in std::fs::read_dir(&snap).into_iter().flatten().flatten() {
                let src = entry.path();
                if src.file_name().and_then(|s| s.to_str()) == Some("manifest.json") { continue; }
                let Ok(rel) = src.strip_prefix(&snap) else { continue };
                let dst = upd.join(rel);
                if let Some(p) = dst.parent() { let _ = std::fs::create_dir_all(p); }
                if src.is_file() { let _ = std::fs::copy(src, dst); }
            }
            u.set_status_text(format!("Откат к {} выполнен", release_id).into());
            refresh_history(&u, &upd);
        });
    }

    ui.run().expect("publisher run");
}

fn save_cfg(ui: &PublisherWindow) {
    let mut val: serde_json::Value = std::fs::read_to_string(cfg_path())
        .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if val.get("last_version").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
        val["last_version"] = serde_json::json!(ui.get_version_text().to_string());
    }
    val["project_dir"] = serde_json::json!(ui.get_project_dir().to_string());
    val["server_root_dir"] = serde_json::json!(ui.get_server_root_dir().to_string());
    val["base_url"] = serde_json::json!(ui.get_base_url().to_string());
    val["also_public"] = serde_json::json!(ui.get_also_public());
    val["changelog"] = serde_json::json!(ui.get_changelog_text().to_string());
    let _ = std::fs::write(cfg_path(), serde_json::to_string_pretty(&val).unwrap_or_default());
}

fn refresh_modules_weak(w: &slint::Weak<PublisherWindow>, dist: &Path, upd: &Path) {
    let _ = slint::invoke_from_event_loop({
        let w = w.clone();
        let dist = dist.to_path_buf();
        let upd = upd.to_path_buf();
        move || {
            if let Some(u) = w.upgrade() { refresh_modules(&u, &dist, &upd); }
        }
    });
}

fn refresh_history_weak(w: &slint::Weak<PublisherWindow>, upd: &Path) {
    let _ = slint::invoke_from_event_loop({
        let w = w.clone();
        let upd = upd.to_path_buf();
        move || {
            if let Some(u) = w.upgrade() { refresh_history(&u, &upd); }
        }
    });
}
