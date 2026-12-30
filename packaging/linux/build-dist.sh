#!/usr/bin/env bash
# Сборка переносимого Linux-дистрибутива INCY RS в dist/incy-rs-linux-x64.tar.gz
set -euo pipefail
cd "$(dirname "$0")/../.."

export PATH="$HOME/.cargo/bin:$PATH"
TARGET=${TARGET:-x86_64-unknown-linux-gnu}
DIST="dist/incy-rs-linux-x64"
TAR="dist/incy-rs-linux-x64.tar.gz"
SINGBOX_VERSION=${SINGBOX_VERSION:-}

cargo build -p vpn-ui -p vpn-cli --release --target "$TARGET"

rm -rf "$DIST"
mkdir -p "$DIST"

BIN_DIR="target/$TARGET/release"
[ -d "$BIN_DIR" ] || BIN_DIR="target/release"
cp "$BIN_DIR/vpn-ui" "$DIST/incy-rs"
cp "$BIN_DIR/vpn-cli" "$DIST/incy-vpn"

if [ -z "$SINGBOX_VERSION" ]; then
    SINGBOX_VERSION=$(curl -fsSI https://github.com/SagerNet/sing-box/releases/latest \
        | awk 'BEGIN{IGNORECASE=1} /^location:/{gsub(/\r/,""); print $2}' \
        | sed 's#.*/v##')
fi

CACHE_DIR=".cache"
SB_TAR="$CACHE_DIR/sing-box-$SINGBOX_VERSION-linux-amd64.tar.gz"
mkdir -p "$CACHE_DIR"
if [ ! -f "$SB_TAR" ]; then
    echo "Скачиваю sing-box $SINGBOX_VERSION…"
    curl -fL -o "$SB_TAR" \
        "https://github.com/SagerNet/sing-box/releases/download/v$SINGBOX_VERSION/sing-box-$SINGBOX_VERSION-linux-amd64.tar.gz"
fi

TMP_EXTRACT=$(mktemp -d)
tar -xzf "$SB_TAR" -C "$TMP_EXTRACT"
install -m755 "$TMP_EXTRACT/sing-box-$SINGBOX_VERSION-linux-amd64/sing-box" "$DIST/sing-box"
rm -rf "$TMP_EXTRACT"

install -m644 assets/incy-rs.svg "$DIST/incy-rs.svg"
install -m644 packaging/incy-rs.desktop "$DIST/incy-rs.desktop"

cat > "$DIST/README.txt" <<'EOF'
INCY RS для Linux x64
=====================

Запуск из каталога: ./incy-rs
CLI:                ./incy-vpn parse|sub|config|test|daemon ...

Ядро sing-box лежит рядом (./sing-box).
Установка в систему: см. install.sh в репозитории или скопируйте
incy-rs, incy-vpn и sing-box в ~/.local/bin.
EOF

tar -czf "$TAR" -C dist "incy-rs-linux-x64"
ls -lh "$TAR"
sha256sum "$TAR"
