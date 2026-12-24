# 深大校园网自动重连 · SZU Net 2.0（Rust）

一千万以内最好的深圳大学校园网登录软件

校园网认证工具，提供命令行和 Windows 托盘入口。教学办公区使用深澜 SRun，宿舍区使用 ePortal。
支持 Windows 10/11 和 Linux，不支持 iOS。它只负责在**已经接入校园网络**后恢复认证；
不控制网卡开关、Wi-Fi 连接或操作系统的代理设置。仅用于自己的校园网账号。

## 从 C++ 版升级

先从托盘退出旧程序，只用新版托盘 EXE 替换旧 EXE。**保留自己的 config.ini，不要用空白模板覆盖。**
相同 Windows 用户和电脑可直接读取原版 DPAPI 密文。家庭目录或用户名下的私人配置不要放进 Git。
仓库模板默认 iPad UA；留空时发送 SZU Net 版本、操作系统与架构，而非读取浏览器 UA。
UA 不决定学校对接入设备的分类。上一个 C++ 版本：[d9463c1](https://github.com/Any0x79/szu-net-cli/tree/d9463c1757354a9cfa9672155d0a9f66beed4bc4)。

## 使用

Windows 发行包中双击 `SZU-Net.exe` 启动托盘程序。右键点击通知区域中的 SZU Net 图标，
可查看运行状态、编辑同目录的 `config.ini`，或勾选开机自启动。保存配置后选择「重新运行」应用更改。
自动模式完成一轮认证后，托盘继续保留最后的结果。启用开机自启动后，程序会在当前用户登录 Windows 时运行。

1. 接入可信校园网，无需填写网关。每轮检测重新读取系统当前 IPv4 网关；旧版 gateway_ipv4 项会被忽略，可删除。
   Windows 自动模式只选择有网关、通过 DHCP 获得 IPv4 的网卡；Linux 根据系统默认路由选择。
   DHCP 不能证明网络身份，离开可信网络时请暂停自动登录，尤其是使用 HTTP 时。
2. 编辑随项目提供的 `config.ini`。设置 `profile=auto` 后，在 `[teaching]` 和 `[dorm]`
   分别填写 `username` 和 `password`。账号按门户要求填写，
   包括必要的运营商后缀。自动模式使用当前已连接的任一配置校园网卡，直接并行启动两套认证。
   教学区先向 SRun 获取挑战值再提交登录，宿舍区直接向 ePortal 提交登录。
   两边返回或超时后报告各自结果并退出。也可设置 `profile=teaching` 或 `profile=dorm`
   使用单区监控。
3. Windows 下填写明文密码，启动或重载有效配置后自动用当前用户的 DPAPI 加密并写回 `password=dpapi:...`。换电脑或 Windows 账户时请重新填入原密码。Linux 仍为明文。请将个人配置放在仓库外的私有目录，
   Linux 上建议使用 `chmod 600 config.ini`。不要上传或分享已填好的文件。
   `interface=auto`（也可留空或省略）仅在候选网卡唯一时生效；多网卡或静态地址可用 `--list-networks` 查看并指定接口 ID。
4. 在自动模式运行 `szu-net` 或 `szu-net --once`，直接认证一次。至少一个门户接受认证时退出码为 0。
   单区模式运行 `szu-net` 开启持续监控，`Ctrl+C` 停止。单区可用 `szu-net --interval 5` 临时指定
   5 秒，命令行选项优先于 INI 中的 `interval_seconds`。两种模式都可手动运行 `szu-net --check`
   查看连通性，且无须提交密码。缺省使用当前目录的 `config.ini`。
   单区单次执行或手动检查在线时退出码为 0。认证失败、离线或未能验证时为 1，配置或本地错误时为 2。

**宿舍区 HTTP：** 样例的 ePortal 地址来自
[参考项目](https://github.com/Georgeupup/szu-network-guardian)，并非对当前校内配置的实测。
如果有可信且证书有效的 HTTPS 入口，使用它。若只有 HTTP，确认接入正确校园网，并接受密码
可被同一网络上的其他方截获的风险后，才在 `[dorm]` 中设置 `allow_insecure_http=true`。
网卡、网关及私网地址检查不能证明 HTTP 服务器身份。不要启用用于其他网站的重要密码。

### 单区检测与排查

- 首轮立即执行，正常检查间隔可设为 5–86400 秒，省略设置时默认为 180 秒。各区独立检查，
  物理链路未接入时只等待。临时故障最早 15 秒后重试并退避至 15 分钟。明确的账号或密码拒绝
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
