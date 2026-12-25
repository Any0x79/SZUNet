//! ANSI navigation for interactive terminals. Forms use the normal line editor.
use super::*;
use std::io::Read;

const ITEMS: [(&str, &str); 5] = [
    ("账号与设置", "登录区域、账号、密码和检测间隔"),
    ("网络接口", "查看本机地址、网关和候选网卡"),
    ("检测外网", "只检查连通性，不提交密码"),
    ("登录一次", "使用已保存的配置尝试认证"),
    ("持续监控", "定时检测，掉线时尝试重新认证"),
];
struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = write!(io::stdout(), "\x1b[0m\x1b[?25h\x1b[?1049l");
    }
}

fn key() -> R<u8> {
    // SAFETY: the descriptor is stdin and the attributes are initialized by tcgetattr.
    let _restore = unsafe {
        let mut saved = std::mem::MaybeUninit::uninit();
        if libc::tcgetattr(0, saved.as_mut_ptr()) != 0 {
            return Err("无法读取终端属性");
        }
        let saved = saved.assume_init();
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 1;
        if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
            return Err("无法切换终端");
        }
        Echo(saved)
    };
    io::stdout().flush().map_err(|_| "终端写入失败")?;
    let mut input = io::stdin().lock();
    let mut next = || {
        let mut b = [0];
        match input.read(&mut b) {
            Ok(1) => Ok(Some(b[0])),
            Ok(_) => Ok(None),
            Err(_) => Err("读取按键失败"),
        }
    };
    let Some(k) = next()? else { return Ok(0) };
    if k != 27 {
        return Ok(k);
    }
    if !matches!(next()?, Some(b'[' | b'O')) {
        return Ok(27);
    }
    Ok(match next()? {
        Some(b'A') => b'k',
        Some(b'B') => b'j',
        _ => 0,
    })
}

fn size() -> (u16, u16) {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ writes a winsize to this live pointer.
    unsafe {
        libc::ioctl(1, libc::TIOCGWINSZ, &mut ws);
    }
    (ws.ws_col, ws.ws_row)
}
fn header(title: &str) {
    print!("\x1b[H\x1b[2J\x1b[?25l");
    println!(
        "  \x1b[1;30;46m SZU NET \x1b[0m  \x1b[1m{title}\x1b[0m    \x1b[90mv{}\x1b[0m\n",
        env!("CARGO_PKG_VERSION")
    );
}
fn draw(doc: &Document, index: usize, last: &str, dimensions: (u16, u16)) {
    let f = &doc.fields;
    let wide = dimensions.0 >= 60 && dimensions.1 >= 18;
    header("校园网控制台");
    let ready = match f.mode {
        0 => doc.saved.iter().all(|v| *v),
        i => doc.saved[i - 1],
    };
    let state = if ready {
        "\x1b[32m● 已存密码"
    } else {
        "\x1b[33m○ 待配置"
    };
    println!(
        "  {state}\x1b[0m   {}   {} 秒",
        ["自动选区", "宿舍区", "教学区"][f.mode],
        f.interval.escape_debug()
    );
    if wide {
        println!(
            "  \x1b[90m账号  {}   ·   网卡  {} / {}\x1b[0m",
            if f.split { "分区" } else { "共用" },
            f.adapters[0].escape_debug(),
            f.adapters[1].escape_debug()
        );
        println!("\n  \x1b[36m操作\x1b[0m");
    }
    for (i, (name, desc)) in ITEMS.iter().enumerate() {
        let style = if i == index {
            "\x1b[1;30;46m ›"
        } else {
            "  "
        };
        print!("  {style} {}  {name}  \x1b[0m", i + 1);
        if wide {
            print!("   \x1b[90m{desc}\x1b[0m");
        }
        println!();
    }
    println!("\n  \x1b[36m最近状态\x1b[0m  {last}");
    println!("\n  ↑↓ 选择  Enter 打开  q 退出");
    if wide {
        println!("  \x1b[90m数字 1–5 快捷操作   ·   r 刷新配置\x1b[0m");
    }
}
pub(super) fn start(path: &Path) -> R<i32> {
    let mut doc = Document::open(path)?;
    print!("\x1b[?1049h");
    let _screen = Screen;
    let mut index = 0;
    let mut last = String::from("尚未检测");
    loop {
        let dimensions = size();
        draw(&doc, index, &last, dimensions);
        let k = loop {
            let k = key()?;
            if k != 0 || size() != dimensions {
                break k;
            }
        };
        match k {
            b'q' | b'Q' | 3 | 4 | 27 => break,
            b'k' => {
                index = (index + ITEMS.len() - 1) % ITEMS.len();
                continue;
            }
            b'j' | 9 => {
                index = (index + 1) % ITEMS.len();
                continue;
            }
            b'r' => {
                doc = Document::open(path)?;
                last = "已重新读取配置".into();
                continue;
            }
            b'1'..=b'5' => index = (k - b'1') as usize,
            10 | 13 => (),
            _ => continue,
        }
        header(ITEMS[index].0);
        println!("  {}\n", ITEMS[index].1);
        print!("\x1b[?25h");
        let result = match index {
            0 => {
                println!("配置：{path:?}\n");
                edit(path, &doc)
            }
            1 => {
                let list = network::list();
                if list.is_empty() {
                    println!("没有找到 IPv4 网卡");
                }
                for n in list {
                    println!(
                        "  \x1b[36m{}\x1b[0m   {}\n  IPv4  {}   网关  {}\n",
                        n.id.escape_debug(),
                        if n.auto_eligible {
                            "自动候选"
                        } else {
                            "非自动候选"
                        },
                        n.ip,
                        n.gateway
                    );
                }
                Ok(())
            }
            2 => execute_status(path, Mode::Check, &mut last),
            _ => {
                if ask("仅限可信校园网，宿舍区 HTTP 明文传输。输入 y 确认")? != "y"
                {
                    continue;
                }
                execute_status(
                    path,
                    if index == 3 {
                        Mode::Once
                    } else {
                        Mode::Monitor
                    },
                    &mut last,
                )
            }
        };
        match result {
            Err(e) => {
                println!("\n  \x1b[33m{e}\x1b[0m");
                last = e.into();
            }
            Ok(()) => {
                if index == 0 {
                    doc = Document::open(path)?;
                }
            }
        }
        print!("\n  \x1b[90m回车返回控制台   q 退出\x1b[0m\x1b[?25l");
        loop {
            match key()? {
                3 | 4 | b'q' | b'Q' => return Ok(0),
                10 | 13 | 27 => break,
                _ => (),
            }
        }
    }
    Ok(0)
}
