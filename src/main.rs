#[cfg(target_os = "linux")]
mod tui;
use std::{path::PathBuf, sync::atomic::AtomicBool};
use szu_net::{config, network, run, Mode};
fn cli() -> Result<i32, &'static str> {
    let mut args = std::env::args().skip(1);
    let mut path: Option<PathBuf> = None;
    #[cfg(target_os = "linux")]
    let mut init = false;
    #[cfg(target_os = "linux")]
    let mut interactive = false;
    let mut mode = Mode::Monitor;
    let mut profile = None;
    let mut interval = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => path = Some(args.next().ok_or("Missing path")?.into()),
            #[cfg(target_os = "linux")]
            "--init" => init = true,
            #[cfg(target_os = "linux")]
            "--tui" => interactive = true,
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
                #[cfg(target_os = "linux")]
                println!("szu-net --tui [--config PATH]    终端设置与监控\nszu-net --init [--config PATH]   创建私有配置，不覆盖已有文件");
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
    #[cfg(target_os = "linux")]
    let path = match path {
        Some(path) => path,
        None if !init && std::path::Path::new("config.ini").exists() => "config.ini".into(),
        None => szu_net::linux::config_path()?,
    };
    #[cfg(target_os = "linux")]
    if interactive {
        if init || mode != Mode::Monitor || profile.is_some() || interval.is_some() {
            return Err("--tui 只可搭配 --config");
        }
        return tui::start(&path);
    }
    #[cfg(target_os = "linux")]
    if init {
        if mode != Mode::Monitor || profile.is_some() || interval.is_some() {
            return Err("--init 不可与运行选项混用");
        }
        szu_net::linux::init(&path)?;
        println!("已创建配置：{}", path.display());
        return Ok(0);
    }
    #[cfg(not(target_os = "linux"))]
    let path = path.unwrap_or_else(|| "config.ini".into());
    let configs = config::load(&path, profile.as_deref(), interval)?;
    #[cfg(target_os = "linux")]
    let _lock = if mode == Mode::Monitor {
        Some(szu_net::linux::monitor_lock(&path)?)
    } else {
        None
    };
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
