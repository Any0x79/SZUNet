//! Line-oriented terminal UI. No display server or alternate-screen state.
mod dashboard;
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use szu_net::{
    config::{
        self,
        editor::{Document, Fields},
    },
    linux, network, run, Mode,
};
use zeroize::Zeroizing;
type R<T> = Result<T, &'static str>;

fn ask(label: &str) -> R<String> {
    print!("{label} › ");
    io::stdout().flush().map_err(|_| "终端写入失败")?;
    let mut s = String::new();
    if io::stdin().read_line(&mut s).map_err(|_| "读取失败")? == 0 {
        return Err("输入结束");
    }
    while s.ends_with(['\r', '\n']) {
        s.pop();
    }
    Ok(s)
}

struct Echo(libc::termios);
impl Drop for Echo {
    fn drop(&mut self) {
        // SAFETY: saved attributes belong to the same stdin descriptor.
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}
fn password() -> R<Zeroizing<String>> {
    let _restore = if io::stdin().is_terminal() {
        // SAFETY: tcgetattr initializes the buffer on success.
        unsafe {
            let mut old = std::mem::MaybeUninit::uninit();
            if libc::tcgetattr(0, old.as_mut_ptr()) != 0 {
                return Err("无法读取终端属性");
            }
            let old = old.assume_init();
            let mut quiet = old;
            quiet.c_lflag &= !(libc::ECHO | libc::ISIG);
            if libc::tcsetattr(0, libc::TCSANOW, &quiet) != 0 {
                return Err("无法隐藏密码");
            }
            Some(Echo(old))
        }
    } else {
        None
    };
    let s = Zeroizing::new(ask("密码（留空保留，Ctrl+C 后回车取消）")?);
    println!();
    if s.chars().any(char::is_control) {
        return Err("已取消");
    }
    Ok(s)
}

fn edit(path: &Path, doc: &Document) -> R<()> {
    let old = &doc.fields;
    let mode = match ask("模式：1 自动  2 宿舍  3 教学（回车保留）")?.as_str() {
        "1" => 0,
        "2" => 1,
        "3" => 2,
        "" => old.mode,
        _ => return Err("模式无效"),
    };
    let mut f = Fields {
        mode,
        interval: old.interval.clone(),
        ua: old.ua.clone(),
        split: old.split,
        names: old.names.clone(),
        adapters: old.adapters.clone(),
        passwords: Default::default(),
    };
    let seconds = ask(&format!(
        "检测间隔（秒，当前 {}）",
        old.interval.escape_debug()
    ))?;
    if !seconds.is_empty() {
        f.interval = seconds;
    }
    f.split = match ask("账号：1 两区共用  2 分开设置（回车保留）")?.as_str() {
        "1" => false,
        "2" => true,
        "" => old.split,
        _ => return Err("选择无效"),
    };
    let source = if !f.split && old.split && mode == 2 {
        1
    } else {
        0
    };
    for i in 0..2 {
        if (!f.split && i != source) || (f.split && mode != 0 && mode != i + 1) {
            continue;
        }
        let zone = if !f.split {
            "共用"
        } else {
            ["宿舍", "教学"][i]
        };
        let user = ask(&format!("{zone}账号（当前 {:?}）", f.names[i]))?;
        if !user.is_empty() {
            f.names[i] = user;
        }
        f.passwords[i] = password()?;
        if f.passwords[i].is_empty() && f.names[i] != old.names[i] {
            return Err("更换账号时请重新输入密码");
        }
    }
    println!("密码明文保存在 INI。共用账号会覆盖两区设置中的账号和密码。");
    if ask("输入 y 保存，其余取消")? == "y" {
        doc.save(path, &f, source)?;
        println!("配置已保存");
    }
    Ok(())
}

fn execute(path: &Path, mode: Mode) -> R<()> {
    execute_status(path, mode, &mut String::new())
}
fn execute_status(path: &Path, mode: Mode, last: &mut String) -> R<()> {
    let configs = config::load(path, None, None)?;
    let _lock = if mode != Mode::Check {
        Some(linux::monitor_lock(path)?)
    } else {
        None
    };
    let stop = AtomicBool::new(false);
    let latest = std::sync::Mutex::new(last);
    let report = |kind: &str, msg: &str| {
        let text = szu_net::status_zh(msg);
        println!("[{kind}] {text}");
        if let Ok(mut state) = latest.lock() {
            **state = text.to_owned();
        }
    };
    let code = if mode == Mode::Monitor {
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| run(&configs, mode, &stop, report));
            let _ = ask("监控中，回车停止并返回");
            stop.store(true, Ordering::Relaxed);
            worker.join().unwrap_or(1)
        })
    } else {
        run(&configs, mode, &stop, report)
    };
    println!("任务结束（{code}）");
    Ok(())
}

pub fn start(path: &Path) -> R<i32> {
    if io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb")
    {
        return dashboard::start(path);
    }
    println!("SZU Net  │  校园网终端\n配置：{path:?}");
    loop {
        let doc = Document::open(path)?;
        let f = &doc.fields;
        println!("\n{} · 每 {} 秒 · {}\n[1] 设置  [2] 网卡  [3] 仅检测  [4] 登录一次  [5] 持续监控  [q] 退出",
            ["自动","宿舍","教学"][f.mode],f.interval.escape_debug(),
            if f.names.iter().all(String::is_empty){"待配置"}else{"已填写账号"});
        let choice = match ask("选择") {
            Ok(v) => v,
            Err("输入结束") => break,
            Err(e) => return Err(e),
        };
        let result = match choice.trim() {
            "q" | "Q" => break,
            "1" => edit(path, &doc),
            "2" => {
                for n in network::list() {
                    println!("{:?}  {}  网关 {}", n.id, n.ip, n.gateway);
                }
                Ok(())
            }
            "3" => execute(path, Mode::Check),
            "4" | "5" => {
                if ask("仅在可信校园网使用，宿舍区 HTTP 明文传输。输入 y 继续")? != "y"
                {
                    continue;
                }
                execute(
                    path,
                    if choice.trim() == "4" {
                        Mode::Once
                    } else {
                        Mode::Monitor
                    },
                )
            }
            _ => Err("请选择菜单编号"),
        };
        if let Err(e) = result {
            println!("提示：{e}");
        }
    }
    Ok(0)
}
