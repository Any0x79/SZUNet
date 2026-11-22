# 深大校园网自动重连 · SZU Net CLI

校园网认证工具，提供命令行和 Windows 托盘入口。教学办公区使用深澜 SRun，宿舍区使用 ePortal。
支持 Windows 10/11 和 Linux，不支持 iOS。它只负责在**已经接入校园网络**后恢复认证；
不控制网卡开关、Wi-Fi 连接或操作系统的代理设置。仅用于自己的校园网账号。

## 使用

Windows 发行包中双击 `bin/szu-net-tray.exe` 启动托盘程序。右键点击通知区域中的 SZU Net 图标，
可查看运行状态、编辑同目录的 `config.ini`，或勾选开机自启动。保存配置后选择「重新运行」应用更改。
自动模式完成一轮认证后，托盘继续保留最后的结果。启用开机自启动后，程序会在当前用户登录 Windows 时运行。

1. 接入对应区域的校园 Wi-Fi 或有线网，在程序所在目录运行 `szu-net --list-networks`
   （Windows：`.\szu-net.exe --list-networks`），记下校园网卡的 `interface` 和 `gateway_ipv4`。
2. 编辑随项目提供的 `config.ini`。设置 `profile=auto` 后，在 `[teaching]` 和 `[dorm]`
   分别填写 `username`、`interface` 和 `gateway_ipv4`，`password` 留空。账号按门户要求填写，
   包括必要的运营商后缀。自动模式使用当前已连接的任一配置校园网卡，直接并行启动两套认证。
   教学区先向 SRun 获取挑战值再提交登录，宿舍区直接向 ePortal 提交登录。
   两边返回或超时后报告各自结果并退出。也可设置 `profile=teaching` 或 `profile=dorm`
   使用单区监控。
3. 在自动模式下分别运行 `szu-net --set-password --profile teaching` 和
   `szu-net --set-password --profile dorm`，在终端中输入对应密码（不回显）。单区模式可省略
   `--profile`。Windows 保存到当前用户的凭据管理器。Linux 保存为
   `~/.config/szu-net/` 中权限为 `0600` 的**未加密**文件，目录权限为 `0700`；
   不要备份到公共位置。两区按账号分别保存密码。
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

## 构建与测试

依赖：C++17、CMake ≥ 3.20、libcurl ≥ 7.85、OpenSSL ≥ 3、JsonCpp。

Linux（Ubuntu 24.04）：

```sh
sudo apt install build-essential cmake ninja-build libcurl4-openssl-dev libssl-dev libjsoncpp-dev
cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build
ctest --test-dir build --output-on-failure
./build/szu-net --help
```

Windows（[MSYS2 UCRT64](https://www.msys2.org/docs/environments/)，不需要 Visual Studio 或 vcpkg）：

打开 **MSYS2 UCRT64** 终端。先执行 `pacman -Syu`；如果提示关闭终端，重新打开 UCRT64 后再执行一次。

```bash
pacman -S --needed mingw-w64-ucrt-x86_64-{gcc,binutils,cmake,ninja,pkgconf,curl,openssl,jsoncpp}
cmake -S . -B build-mingw -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build-mingw
ctest --test-dir build-mingw --output-on-failure
./build-mingw/szu-net.exe --help
```

如果要给没有安装 MSYS2 的机器使用，运行下面的命令整理发行目录，分发整个目录，不要单独复制 EXE。
Windows 构建使用系统信任的 CA 证书，仍然校验 HTTPS 证书和主机名。

```bash
cmake --install build-mingw --prefix build-mingw/dist
bash scripts/bundle-mingw-runtime.sh build-mingw/dist
```

测试使用模拟门户、虚拟等待和测试账号，不请求真实认证接口。校内实测请在两区分别测试：先观察
已在线时不提交密码，再在门户手动注销，等待工具恢复认证；最后断开、接回 Wi-Fi，确认恢复
链路后才重新登录。

## 发到 GitHub

在 GitHub 创建空仓库。提交的 `config.ini` 中，两区的 `username` 和 `password` 均应留空。
若还没有提交，配置本机 Git 作者身份后，运行 `git diff --cached` 审核内容，
再创建初始提交。然后添加自己的远程地址并推送 `main`：

```sh
git remote add origin https://github.com/YOUR-USER/szu-net-cli.git
git push -u origin main
```

Actions 会运行两平台测试并上传构建产物，不自动发布 Release。Windows 产物由 MinGW-w64
构建并包含所需 DLL；解压后保留 `bin/` 下的 EXE、DLL 和 `config.ini` 在同一目录。Linux 的 CI 产物基于
Ubuntu 24.04 并动态链接依赖；如果通过 Actions ZIP 下载，可能需执行 `chmod +x bin/szu-net`。
发布前在两区及两平台验证，并将验证过的包及许可证手动附到 Release。

项目采用 [MIT](LICENSE)，移植及第三方归属见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
