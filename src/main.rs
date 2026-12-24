use std::{path::PathBuf, sync::atomic::AtomicBool};
use szu_net::{config, network, run, Mode};
fn cli() -> Result<i32, &'static str> {
    let mut args = std::env::args().skip(1);
    let mut path = PathBuf::from("config.ini");
    let mut mode = Mode::Monitor;
    let mut profile = None;
    let mut interval = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => path = args.next().ok_or("Missing path")?.into(),
            "--profile" => {
                profile = Some(
                    args.next()
                        .filter(|p| matches!(p.as_str(), "teaching" | "dorm"))
                        .ok_or("Invalid profile")?,
                )
            }
            "--interval" => {
                interval = Some(
                    args.next()
                        .and_then(|x| x.parse().ok())
                        .ok_or("Invalid interval")?,
                )
            }
            "--once" if mode == Mode::Monitor => mode = Mode::Once,
            "--check" if mode == Mode::Monitor => mode = Mode::Check,
            "--help" | "-h" => {
                println!("szu-net [--config PATH] [--profile teaching|dorm] [--interval SECONDS] [--once | --check]\nszu-net --list-networks | --version");
                return Ok(0);
            }
            "--version" => {
                println!("szu-net {}", env!("CARGO_PKG_VERSION"));
                return Ok(0);
            }
            "--list-networks" => {
                for n in network::list() {
                    println!(
                        "interface={} local={} gateway={} auto_eligible={}",
                        n.id, n.ip, n.gateway, n.auto_eligible
                    )
                }
                return Ok(0);
            }
            _ => return Err("Invalid options. Use --help."),
        }
    }
    let configs = config::load(&path, profile.as_deref(), interval)?;
    Ok(run(&configs, mode, &AtomicBool::new(false), |kind, msg| {
        println!("[{kind}] {msg}")
    }))
}
fn main() {
    std::process::exit(cli().unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        2
    }))
}
