# 一千万以内最好的深圳大学校园网登录软件

Wi-Fi 满格，网页却只剩「身份认证」？**SZU Net 帮你把登录这一步补上。**
它在后台定时检查外网，掉线后尝试重新认证。教学区用深澜，宿舍区用 ePortal。至于忘了插网线，它也只能陪你等。

> [!IMPORTANT]
> 只在可信的校园网内使用自己的账号。宿舍区默认门户通过 HTTP 明文传输密码，离校前请退出监控。不要分享填过密码的 `config.ini`。

## Windows：三步上网

Windows 版用系统自带的 DirectWrite 和 Direct2D 绘制界面，不用另装字体或图形框架。之前的版本曾刚好做到 666 KB，没用 UPX。现在让字好看比凑数字重要。

1. **先连校园网。** 把 `SZU-Net.exe` 放进一个可写的文件夹，双击运行。升级时先退出旧版，只换 EXE，留下自己的 `config.ini`。
2. **左键点击托盘里的 S → 设置。** 填校园卡账号和密码。两区默认共用账号，不确定选哪个区就选「自动」。
3. **点「保存并应用」。** 左键点 S 看运行状态。「重新运行」会按已保存的配置重启监控。关窗口只是收起，点「退出程序」才算下班。开机自启动也在「设置」里。

密码由当前 Windows 用户的 DPAPI 加密，配置保存在 EXE 同目录。换电脑或换 Windows 账户，请重新填写密码。

## 托盘里的 S 在忙什么？

| 颜色 | 状态 | 你可以做什么 |
| :--- | :--- | :--- |
| 🟢 绿色 | 外网已连通 | 关掉状态窗口，继续写作业 |
| 🟠 橙色 | 正在重连或等待验证 | 稍等，门户说「成功」还得上网验一遍 |
| 🔴 红色 | 登录或检测失败 | 打开状态页看原因，不一定是密码错了 |
| ⚪ 灰色 | 未接入网络或尚未配置 | 检查网络、网卡和账号设置 |

紫色 S 是应用图标，不是第五种网络故障。

## Linux

### 纯终端（SSH / 无桌面）

只需一个 `szu-net` 可执行文件和一份 INI，不用安装 GTK。构建需要 Rust 1.89+、pkg-config、OpenSSL 开发库和 C 工具链。

```sh
cargo build --locked --release --bin szu-net
cd target/release
./szu-net --tui --config ./config.ini
```

交互终端默认打开全屏控制台。用 ↑↓ 或 j/k 选择、回车打开，r 重读配置，q 退出。数字键直接进入对应页面（无需回车）。TERM=dumb 或重定向时使用逐行菜单。快捷键：**1** 设置账号、模式和间隔，**2** 查看网卡，**3** 只检测，**4** 登录一次，**5** 持续监控（回车停止），**q** 退出。首次保存自动创建配置，无需先运行 --init。密码输入不回显，但文件中为明文。监控时可能出现辅助锁文件，不是第二份配置。不要把真实密码写进仓库跟踪的模板。

省略 --config 时优先使用当前目录已有的 config.ini，否则使用用户配置目录。无人值守运行请去掉 --tui，保留相同的 --config 参数。

### 可选桌面版

桌面版用 egui 绘制。界面、中文界面字形、图标随程序编译，标准版还内置 OpenSSL，无需 GTK、Qt 或另装中文字体。仍需要兼容的 Linux 系统库、系统 CA 证书、X11 或 Wayland 和 OpenGL/EGL 驱动。中文字体为界面子集，不覆盖所有自定义文字。

在仓库根目录用最新稳定版 Rust 构建。Ubuntu / Debian 示例：

```sh
sudo apt install build-essential pkg-config perl
cargo build --locked --release --features linux-desktop --bin szu-net-tray
./target/release/szu-net-tray
```

**本机轻量版（可选）**：只把 OpenSSL 改为动态链接，不裁剪桌面功能。Ubuntu / Debian 需另装 `libssl-dev`；运行时需要兼容的系统 OpenSSL。以下命令使用独立输出目录，不覆盖标准版。不要同时启用 `linux-desktop` 或 `--all-features`，否则会内置 OpenSSL。

```sh
cargo build --locked --release --features linux-lite --bin szu-net-tray --target-dir target/lite
./target/lite/release/szu-net-tray
```

跨机器使用建议复制标准版 `target/release/szu-net-tray`。打开「账号设置」，填写账号密码，点「保存并应用」。支持 StatusNotifierItem 时关窗会最小化，可从托盘恢复；没有托盘时关窗会退出。无图形桌面请使用上面的命令行版。

「账号设置」中的「开启开机自启动」仅在当前用户登录 Linux 桌面时生效。点击即写入 `$XDG_CONFIG_HOME/autostart/szu-net.desktop`（默认在 `~/.config/autostart/`），无需另点保存。再次点击可关闭。请先把程序放到固定位置，移动后需关闭再开启。不要同时启用下文的 systemd 监控服务。

配置默认位于 `~/.config/szu-net/config.ini`，遵循 `XDG_CONFIG_HOME`。**Linux 密码明文保存**，新建文件权限为 `600`。请用普通用户运行，不要复制 Windows 的 DPAPI 密文。

## 常见问题

**手动注销了，怎么还没自动登录？**

程序不盯着浏览器里的注销按钮。自动模式默认每 180 秒检查一次，测试时可把间隔调到 5 秒。「立即检测」只查外网，不会主动提交密码；后台监控照常运行。想保持离线，请先退出程序。

**网关、网卡、设备类型都要填吗？**

网关自动读取，网卡默认 `auto`。多张网卡时可用 `--list-networks` 查看接口，再指定 `interface`。Windows 默认读取系统 UA（不是默认浏览器的 UA），`user_agent=` 留空即可。设备类型只改变请求里的 User-Agent，选 iPad 不会把笔记本变成平板，也不保证学校会分配不同的设备名额。

<details>
<summary>命令行：只检测、登录一次、持续监控</summary>

Linux 首次使用，先创建模板：

```sh
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/szu-net/config.ini"
./target/release/szu-net --init
```

编辑 `"$cfg"` 填好账号密码，再按需选择一条命令：

```sh
./target/release/szu-net --config "$cfg" --check
./target/release/szu-net --config "$cfg" --once
./target/release/szu-net --config "$cfg" --interval 60
```

依次是只查外网、必要时登录一次、每 60 秒监控（Ctrl+C 停止）。单次运行退出码：`0` 在线，`1` 未验证联网，`2` 配置或本地错误。Windows 命令行程序是 `szu-net.exe`，请与托盘程序分目录放置。

手写 INI 可参考[空白模板](config.ini)。`profile=auto` 时在 `[dorm]` 和 `[teaching]` 分别填写 `username`、`password`；只用一区可选 `dorm` 或 `teaching`。`interval_seconds` 支持 5–86400 秒。

</details>

<details>
<summary>Linux：用 systemd 登录后自动启动</summary>

需要登录系统后后台运行时，可退出桌面程序，选用 systemd 用户服务（不要同时启动两个监控）：

```sh
install -Dm755 target/release/szu-net "$HOME/.local/bin/szu-net"
install -Dm644 linux/szu-net.service "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/szu-net.service"
systemctl --user daemon-reload
systemctl --user enable --now szu-net.service
# 停用：systemctl --user disable --now szu-net.service
```

</details>

<details>
<summary>排查：为什么能打开认证页，却还是红色？</summary>

- **门户能打开，不代表外网能用。** 默认检测 Microsoft Connect Test 的状态码和正文。若探测页被放行或拦截，可调整 `[probe]` 的地址、状态码和预期正文。
- **账号被明确拒绝**后，对应区域会暂停登录。核对密码、运营商后缀，修改后保存并应用；命令行版需重启。
- **找不到网卡**时，确认只有一个符合条件的接口。Windows 自动选择有网关的 DHCP 网卡，Linux 根据默认路由选择。
- **开着代理或 VPN** 时，检查 DNS 和路由。程序不读取环境代理，也不会跳过 HTTPS 证书验证。

</details>

<details>
<summary>从源码构建与测试</summary>

使用稳定版 Rust。Windows 可选 MSVC + Windows SDK，或 GNU 工具链 + MSYS2 UCRT64（GCC、windres）。Ubuntu / Debian 命令行版需要 `build-essential pkg-config libssl-dev`。

```sh
cargo test --locked
cargo build --release --locked
```

Windows 将 `target/release/szu-net-tray.exe` 改名为 `SZU-Net.exe` 即可。Linux 命令行程序是 `target/release/szu-net`。桌面版需额外加 `--features linux-desktop`。

在可信私网可用 `python3 tests/local_portal.py EXE LOCAL_IPV4` 测试模拟门户，参数依次为命令行程序路径和本机私网 IPv4，不需要真实校园卡密码。

</details>

---

非校方官方客户端 · [MIT 许可](LICENSE) · [第三方致谢](THIRD_PARTY_NOTICES.md)
