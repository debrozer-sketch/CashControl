use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    slint_build::compile("ui/terminal.slint").unwrap();
    embed_icon();
}

fn embed_icon() {
    if env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.parent().unwrap().join("icon.ico");
    if !ico.is_file() {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc = out.join("app_icon.rc");
    let ico_fwd = ico.display().to_string().replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{ico_fwd}\"\n")).unwrap();
    let obj = out.join("app_icon.o");
    let windres = find_windres();
    let windres = match windres {
        Some(w) => w,
        None => return,
    };
    let outp = Command::new(&windres)
        .args([
            rc.to_string_lossy().as_ref(),
            "-O",
            "coff",
            "-o",
            obj.to_string_lossy().as_ref(),
        ])
        .output();
    let status = outp.as_ref().map(|o| o.status.clone());
    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
        }
        Ok(s) => println!(
            "cargo:warning=windres exit: {s} stderr: {}",
            String::from_utf8_lossy(&outp.as_ref().unwrap().stderr)
        ),
        Err(e) => println!("cargo:warning=windres spawn failed: {e}"),
    }
    println!("cargo:rerun-if-changed={}", ico.display());
}

fn find_windres() -> Option<PathBuf> {
    if let Ok(p) = env::var("CC_WINDRES") {
        let cp = PathBuf::from(p);
        if cp.is_file() {
            return Some(cp);
        }
    }
    let path = env::var("PATH").unwrap_or_default();
    for dir in path.split(';') {
        for name in ["x86_64-w64-mingw32-windres.exe", "windres.exe"] {
            let cand = PathBuf::from(dir).join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}
