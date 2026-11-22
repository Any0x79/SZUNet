#!/usr/bin/env bash
# Copy just the UCRT64 DLLs imported by the installed executables (transitively).
set -euo pipefail
export LC_ALL=C

if [[ $# -ne 1 || ${MSYSTEM:-} != UCRT64 || -z ${MINGW_PREFIX:-} ]]; then
    echo "Usage in MSYS2 UCRT64: $0 INSTALL_DIRECTORY" >&2
    exit 2
fi

prefix=$1
queue=("$prefix/bin/szu-net.exe" "$prefix/bin/szu-net-tray.exe")
system="$(cygpath -u "${SYSTEMROOT:-${SystemRoot:-C:/Windows}}")/System32"
[[ -f "${queue[0]}" && -f "${queue[1]}" && -d "$system" ]] || { echo "Missing installed executable or Windows System32 directory" >&2; exit 1; }
declare -A seen=() packages=()
for ((i=0; i<${#queue[@]}; ++i)); do
    imports=$(objdump -p -- "${queue[i]}" | awk '$1 == "DLL" && $2 == "Name:" {print $3}')
    while IFS= read -r dll; do
        [[ -n "$dll" ]] || continue
        name=${dll,,}
        [[ "$name" =~ ^[a-z0-9_.+-]+\.dll$ ]] || { echo "Unexpected import: $dll" >&2; exit 1; }
        [[ ! -v 'seen[$name]' ]] || continue
        seen[$name]=1
        case "$name" in
            api-ms-*|ext-ms-*) continue ;;  # Windows API sets, not redistributable DLLs.
        esac
        if [[ -f "$system/$dll" ]]; then
            continue
        fi
        file="$MINGW_PREFIX/bin/$name"
        if [[ ! -f "$file" ]]; then
            echo "Missing required non-system DLL: $dll" >&2
            exit 1
        fi
        cp -- "$file" "$prefix/bin/"
        queue+=("$file")
        package=$(pacman -Qqo -- "$file")
        packages[$package]=1
    done <<< "$imports"
done

for package in "${!packages[@]}"; do
    listing=$(pacman -Qlq -- "$package")
    while IFS= read -r notice; do
        if [[ "$notice" == "$MINGW_PREFIX/share/licenses/"* && -f "$notice" ]]; then
            dest="$prefix/third-party/$package/${notice#"$MINGW_PREFIX/share/licenses/"}"
            mkdir -p -- "${dest%/*}"
            cp -- "$notice" "$dest"
        fi
    done <<< "$listing"
done
