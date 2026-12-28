# 给 Windows Codex：图书馆认证

请先确认同步了 Cargo.lock、src/ac_id.rs 和 src/http/dns.rs。Linux 实测深澜入口返回过 18，不要写死；src/lib.rs 在每次教学区登录前从同源 HTTPS 入口获取 ac_id，校验和请求共用它。若开 TUN 后失败，先用 Resolve-DnsName net.szu.edu.cn 看是否落到 198.18.0.0/15，再查 src/network.rs 的 FirstDnsServerAddress、src/http.rs 的 IP_UNICAST_IF 和本地 IPv4 绑定。不要关闭 TLS 校验或改全局 DNS。

在 Windows 上跑 cargo test --locked --all-features 和 cargo build --locked --release --all-features。连单张校园网 DHCP 网卡时，可开关 TUN 分别跑 cargo test --locked --lib ac_id::tests::campus_entry -- --ignored --exact --nocapture，只读取入口，不提交账号。

重点检查 tray_lifecycle 和 100% / 150% 缩放下的 src/bin/tray/panel.rs、panel/theme.rs：默认勾选「两区共用账号和密码」，只显示一套，关闭后显示两套。切换开关和页面后，教学区草稿不能丢失。用临时配置测试 src/config/editor.rs：旧 DPAPI 密文解密后相同且账号相同应默认共用；不同则保留分区，改为共用时需重输密码。关闭后即使两套值相同，重启也应保持关闭。深澜可能把学号映射为内部编号，不要只因 user_name 不同就重新登录。
