use std::path::PathBuf;
use std::time::Instant;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: pollprobe <ip> [app_root]");
        std::process::exit(2);
    }
    let ip = args[1].clone();
    let app_root = PathBuf::from(
        args.get(2)
            .cloned()
            .unwrap_or_else(|| "C:\\Users\\Mihailp\\Desktop\\Soft\\CashControl".into()),
    );
    let data_dir = app_root.join("data");
    let t0 = Instant::now();
    let resp =
        cashcontrol_tauri_lib::cash_ops::collect_cash_info(&ip, &app_root, &data_dir).await;
    println!("collect done in {:?}", t0.elapsed());
    println!("online: {}", resp.online);
    println!("status: {}", resp.status_text);
    for sec in &resp.sections {
        println!("== {} ==", sec.title);
        for r in &sec.rows {
            println!("  {}: {}", r.k, r.v);
        }
    }
}
