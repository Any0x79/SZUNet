# 深大校园网自动重连 · SZU Net 2.0（Rust）

一千万以内最好的深圳大学校园网登录软件

校园网认证工具，提供命令行、Windows 托盘和可选的 Linux 桌面入口。教学办公区使用深澜 SRun，宿舍区使用 ePortal。
支持 Windows 10/11 和 Linux，不支持 iOS。它只负责在**已经接入校园网络**后恢复认证；
不控制网卡开关、Wi-Fi 连接或操作系统的代理设置。仅用于自己的校园网账号。

## 从 C++ 版升级

先从托盘退出旧程序，只用新版托盘 EXE 替换旧 EXE。**保留自己的 config.ini，不要用空白模板覆盖。**
相同 Windows 用户和电脑可直接读取原版 DPAPI 密文。家庭目录或用户名下的私人配置不要放进 Git。
仓库模板默认 iPad UA；留空时发送 SZU Net 版本、操作系统与架构，而非读取浏览器 UA。
UA 不决定学校对接入设备的分类。上一个 C++ 版本：[d9463c1](https://github.com/Any0x79/szu-net-cli/tree/d9463c1757354a9cfa9672155d0a9f66beed4bc4)。

## 使用

### Windows 托盘

双击 `SZU-Net.exe` 后程序在通知区域运行。左键打开「运行状态」，右键「编辑配置」直接进入同一窗口的「设置」页。点 × 只关闭窗口，右键「退出」才停止监控。窗口跟随 Windows 的应用颜色模式切换浅色和深色，切换时保留未保存的输入，无需重启或额外配置。

- **运行状态**显示连接结果、模式、网卡、IPv4、检测间隔和最近一次外网检测完成时间。「立即检测」只检查外网，不会主动提交账号密码。原有后台认证仍按配置独立运行。
- **设置**可修改账号、密码、登录模式、设备类型、检测间隔（5–86400 秒）和开机自启动。设备类型可选 iPad、电脑（Windows 浏览器）、安卓（手机浏览器）、程序默认或自定义 UA。「程序默认」保留空值，使用客户端自身标识。这只影响 User-Agent，不改变实际网卡类型，也不保证校园网按该类型分配设备名额。切换标签保留未保存的编辑。
- **高级设置**可选择两区网卡、启用教学区独立账号，或在设备类型选「自定义 UA」后编辑请求头。已保存的密码不回显，留空保持原密文。现有两区凭据不同时保留独立设置，合并时需确认使用哪一套。
- **保存并应用**将改动写入同目录的 `config.ini`，新密码先经当前 Windows 用户的 DPAPI 加密。首次使用可通过设置创建文件。保留原注释和未展示的配置；底层地址等仍可在 INI 内修改。文件被其他编辑器更改时，请取消草稿再打开设置。仅切换开机自启动不会重启认证。
- 如已通过「设置」保存配置，无需再手动编辑 INI。右键可直接重新运行或切换开机自启动。

### Linux（开发分支）

使用稳定版 Rust（1.89 或更高）。Ubuntu / Debian 构建桌面版：

```sh
sudo apt install build-essential pkg-config libssl-dev libgtk-3-dev
cargo build --locked --release --features linux-desktop
./target/release/szu-net-tray
```

首次启动在「设置」填入自己的账号密码，点击「保存并应用」开始监控。使用系统 GTK 3 主题。
支持 StatusNotifierItem 的桌面可以从托盘打开窗口或退出；没有托盘时请最小化窗口，关闭即退出。
默认配置在 `~/.config/szu-net/config.ini`（遵循 `XDG_CONFIG_HOME`）。**Linux 本地密码为明文**，
程序新建的 INI 权限为 600。请勿复制 Windows 的 DPAPI 密文、上传私人配置或使用 sudo 运行程序。

无图形环境时可省略 GTK 依赖，使用 `cargo build --locked --release --bin szu-net`。
在首次配置时运行 `./target/release/szu-net --init` 创建空白模板，不会覆盖已存在的配置。
CLI 优先读取 `--config` 指定文件，其次是当前目录的 config.ini，最后是用户配置。仓库根目录含空白模板，建议明确指定：

```sh
./target/release/szu-net --list-networks
./target/release/szu-net --config "${XDG_CONFIG_HOME:-$HOME/.config}/szu-net/config.ini" --check
```

需要登录系统后后台运行时，可退出桌面程序，选用 systemd 用户服务（不要同时启动两个监控）：

```sh
install -Dm755 target/release/szu-net "$HOME/.local/bin/szu-net"
install -Dm644 linux/szu-net.service "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/szu-net.service"
systemctl --user daemon-reload
systemctl --user enable --now szu-net.service
# 停用：systemctl --user disable --now szu-net.service
```

### 手动配置和命令行

1. 接入可信校园网，无需填写网关。每轮检测重新读取系统当前 IPv4 网关；旧版 gateway_ipv4 项会被忽略，可删除。
   Windows 自动模式只选择有网关、通过 DHCP 获得 IPv4 的网卡；Linux 根据系统默认路由选择。
   DHCP 不能证明网络身份，离开可信网络时请暂停自动登录，尤其是使用 HTTP 时。
2. 编辑随项目提供的 `config.ini`。设置 `profile=auto` 后，在 `[teaching]` 和 `[dorm]`
   分别填写 `username` 和 `password`。账号按门户要求填写，
   包括必要的运营商后缀。自动模式先检测外网，离线时优先尝试宿舍区，未恢复再尝试教学区。
   教学区先向 SRun 获取挑战值再提交登录，宿舍区直接向 ePortal 提交登录。
   外网验证通过即停止本轮尝试。也可设置 `profile=teaching` 或 `profile=dorm`
   使用单区监控。
3. Windows 下填写明文密码，启动或重载有效配置后自动用当前用户的 DPAPI 加密并写回 `password=dpapi:...`。换电脑或 Windows 账户时请重新填入原密码。Linux 仍为明文。请将个人配置放在仓库外的私有目录，
   Linux 上建议使用 `chmod 600 config.ini`。不要上传或分享已填好的文件。
   `interface=auto`（也可留空或省略）仅在候选网卡唯一时生效；多网卡或静态地址可用 `--list-networks` 查看并指定接口 ID。
4. 运行 `szu-net --once` 仅执行一轮检测和必要的认证，外网验证成功时退出码为 0。
   运行 `szu-net` 开启持续监控，`Ctrl+C` 停止。可用 `szu-net --interval 5` 临时指定
   5 秒，命令行选项优先于 INI 中的 `interval_seconds`。两种模式都可手动运行 `szu-net --check`
   查看连通性，且无须提交密码。缺省使用当前目录的 `config.ini`。
   单次执行或手动检查在线时退出码为 0。认证失败、离线或未能验证时为 1，配置或本地错误时为 2。

**宿舍区 HTTP：** 样例的 ePortal 地址来自
[参考项目](https://github.com/Georgeupup/szu-network-guardian)，并非对当前校内配置的实测。
宿舍区默认允许向配置的私网 IPv4 门户发起 HTTP 登录，无需额外开关。旧版开关不再生效。
HTTP 会明文传输密码，DPAPI 仅保护本地存储。请只在可信校园网运行，若有可信 HTTPS 入口请优先使用。
网卡、网关及私网地址检查不能证明 HTTP 服务器身份。不要启用用于其他网站的重要密码。

### 单区检测与排查

- 首轮立即执行，正常检查间隔可设为 5–86400 秒，省略设置时默认为 180 秒。各区独立检查，
  物理链路未接入时只等待。自动模式按配置间隔检测外网，认证任务不重叠，打开的状态窗口自动刷新。单区临时故障最早 15 秒后重试并退避至 15 分钟。明确的账号或密码拒绝
  会暂停对应区域的认证，修改凭据后重启。
- 教学区只有 [深大 SRun](https://www1.szu.edu.cn/nc/view.asp?id=639) 明确报告未认证才登录，
  会话在线而探测失败不会重复提交。默认 `ac_id=1`，只在校方认证页面显示其他值时调整。
- 宿舍区根据已知门户跳转或两次探测失败且门户可达触发登录。门户确认后仍需验证外网，
  否则只报告门户已接受。默认使用 Microsoft Connect Test，可在 `[probe]` 更换
  `url`、`expected_status`、`expected_body`；响应正文去除首尾空白后精确比对。
  如果检测页本身不稳定或被放行，换用在该网络能可靠区分已认证和未认证的探测页。
- 请求通过选定网卡的 IPv4 地址直连，不读环境代理，也不跟随重定向。域名解析仍依赖系统 DNS；
  遇到全局 TUN、Fake-IP 或门户证书验证失败时，先确认直连 DNS、路由、系统时间及信任链。
  不提供关闭证书校验的选项。不在日志输出凭据、请求地址或响应原文。

## Rust 构建与测试

使用稳定版 Rust 和 Cargo。Windows x64 可用 MSVC + Windows SDK，或 GNU 工具链搭配
MSYS2 UCRT64 的 GCC 和 windres。GNU 链接工具遇到中文路径问题时，将工具链与
CARGO_TARGET_DIR 放到纯英文路径。Linux 需安装 pkg-config 和 libssl-dev。

```sh
cargo test --locked
cargo build --release --locked
```

Windows 将 target/release/szu-net-tray.exe 改名为 SZU-Net.exe 与 config.ini 放在一起即可。
命令行程序 target/release/szu-net.exe 是可选工具，请放在不同目录，以免 Windows 文件名冲突。
Linux 使用 target/release/szu-net。Actions 构建两平台的产物，不自动创建 Release。

可选集成测试（Python 3）：在受信任的私网运行
`python tests/local_portal.py EXE LOCAL_IPV4`，分别传入命令行程序路径、本机私网
IPv4。仅使用临时测试配置和模拟门户，验证只检查、认证恢复和拒绝处理。
真实网络请先用 `--check`，手动注销后再验证断线重连。

项目采用 [MIT](LICENSE)，移植及第三方归属见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
