use std::path::PathBuf;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: pollprobe2 <ip> [app_root]");
        std::process::exit(2);
    }
    let ip = args[1].clone();
    let app_root = PathBuf::from(
        args.get(2)
            .cloned()
            .unwrap_or_else(|| "C:\\Users\\Mihailp\\Desktop\\Soft\\CashControl".into()),
    );
    let data_dir = app_root.join("data");

    let t = Instant::now();
    let session = match cashcontrol_tauri_lib::cash_ops::connect_ssh(&ip, &data_dir).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[{:?}] connect error: {e}", t.elapsed());
            std::process::exit(1);
        }
    };
    eprintln!("[{:?}] connected", t.elapsed());

    let mod_res = session
        .exec(
            "cat /home/tc/storage/crystal-cash/config/register-modules.xml 2>/dev/null",
            Some(Duration::from_secs(10)),
        )
        .await;
    eprintln!("[{:?}] mod exec done: ok={}", t.elapsed(), mod_res.is_ok());

    let mod_part = mod_res
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let ct = cashcontrol_tauri_lib::cash_ops::resolve_cash_type_dynamic(&app_root, &mod_part);
    eprintln!("[{:?}] cash_type: {ct}", t.elapsed());

    let used_pw = session
        .successful_password_async()
        .await
        .unwrap_or_default();
    eprintln!("[{:?}] used_pw len={}", t.elapsed(), used_pw.len());

    let secs = cashcontrol_tauri_lib::cash_ops::collect_custom_collectors(
        &session,
        &ip,
        &ct,
        &used_pw,
        &app_root,
    )
    .await;
    eprintln!("[{:?}] collectors done: {} sections", t.elapsed(), secs.len());
    for sec in &secs {
        println!("== {} ==", sec.title);
        for r in &sec.rows {
            println!("  {}: {}", r.k, r.v);
        }
    }
    session.disconnect().await;
    eprintln!("[{:?}] disconnected", t.elapsed());
}
