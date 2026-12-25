#!/bin/sh
# 在仓库根目录运行；可传入单独的构建输出目录。
set -eu
src=${1:-target/release}/szu-net-tray
bin=${HOME:?}/.local/bin/szu-net-tray
case ${XDG_DATA_HOME:-} in
    /*) data=$XDG_DATA_HOME ;;
    *) data=$HOME/.local/share ;;
esac
if ! test -x "$src"; then
    echo '请先执行 cargo build --locked --release --features linux-desktop' >&2
    exit 1
fi
# Desktop Entry 的 Exec 不是 shell 命令，避免字段码和双重转义。
case "$bin" in
    *[\"\$\`%\\]*|*'
'*) echo '主目录包含启动器不支持的特殊字符' >&2; exit 1 ;;
esac
install -Dm755 "$src" "$bin"
install -Dm644 /dev/stdin "$data/applications/szu-net.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=SZU Net
Name[zh_CN]=深圳大学校园网
Exec="$bin"
Icon=network-workgroup
Terminal=false
Categories=Network;
ENTRY
