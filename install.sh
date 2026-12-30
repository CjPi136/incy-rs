#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

export PATH="$HOME/.cargo/bin:$PATH"
cargo build -p vpn-ui -p vpn-cli --release

if [ ! -x bin/sing-box ]; then
    mkdir -p bin
    ver=$(curl -fsSI https://github.com/SagerNet/sing-box/releases/latest \
        | awk 'BEGIN{IGNORECASE=1} /^location:/{gsub(/\r/,""); print $2}' \
        | sed 's#.*/v##')
    echo "Скачиваю sing-box $ver…"
    tmp=$(mktemp -d)
    curl -fsSL -o "$tmp/sing-box.tar.gz" \
        "https://github.com/SagerNet/sing-box/releases/download/v$ver/sing-box-$ver-linux-amd64.tar.gz"
    tar -xzf "$tmp/sing-box.tar.gz" -C "$tmp"
    install -m755 "$tmp/sing-box-$ver-linux-amd64/sing-box" bin/sing-box
    rm -rf "$tmp"
fi

mkdir -p "$HOME/.local/bin" "$HOME/.local/share/incy-rs/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/scalable/apps"
install -m755 target/release/vpn-ui "$HOME/.local/bin/incy-rs"
install -m755 target/release/vpn-cli "$HOME/.local/bin/incy-vpn"
install -m755 bin/sing-box "$HOME/.local/share/incy-rs/bin/sing-box"
install -m644 assets/incy-rs.svg "$HOME/.local/share/icons/hicolor/scalable/apps/incy-rs.svg"
install -m644 packaging/incy-rs.desktop "$HOME/.local/share/applications/incy-rs.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$HOME/.local/share/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
echo "Установлено: ~/.local/bin/incy-rs (ярлык INCY RS в меню приложений)"
