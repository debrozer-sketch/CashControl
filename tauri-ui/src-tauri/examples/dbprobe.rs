// Отладочный доступ к кассе по SSH с паролями из data/ профиля dist.
// Запуск: dbprobe <ip> <команда>
use std::path::PathBuf;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: dbprobe <ip> <command...>");
        std::process::exit(2);
    }
    let ip = args[1].clone();
    let raw = &args[2];
    let cmd = if let Some(path) = raw.strip_prefix('@') {
        std::fs::read_to_string(path).expect("read cmd file")
    } else {
        args[2..].join(" ")
    };
    let data_dir = PathBuf::from("D:\\Project\\CashControl4\\dist\\CashControl\\data");
    let session = match cashcontrol_tauri_lib::cash_ops::connect_ssh(&ip, &data_dir).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("connect error: {e}");
            std::process::exit(1);
        }
    };
    match session.exec(&cmd, Some(Duration::from_secs(25))).await {
        Ok(out) => {
            println!("--- exit: {} ---", out.exit_code);
            println!("{}", String::from_utf8_lossy(&out.stdout));
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                println!("--- stderr ---");
                println!("{err}");
            }
        }
        Err(e) => {
            eprintln!("exec error: {e}");
            std::process::exit(1);
        }
    }
    session.disconnect().await;
}
