#!/usr/bin/env bash
# Кросс-сборка INCY RS под Windows (x86_64) с Linux через cargo-xwin (MSVC).
set -euo pipefail
cd "$(dirname "$0")/../.."

TARGET=${TARGET:-x86_64-pc-windows-msvc}
DIST="dist/incy-rs-windows-x64"
ZIP="dist/incy-rs-windows-x64.zip"
SINGBOX_VERSION=${SINGBOX_VERSION:-}

if ! command -v cargo-xwin >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo-xwin" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo-xwin >/dev/null 2>&1; then
    echo "cargo-xwin не найден. Установите: cargo install cargo-xwin" >&2
    exit 1
fi
if ! rustup target list --installed | grep -qx "$TARGET"; then
    rustup target add "$TARGET"
fi

cargo xwin build -p vpn-ui -p vpn-cli --release --target "$TARGET"

rm -rf "$DIST"
mkdir -p "$DIST"
cp "target/$TARGET/release/vpn-ui.exe" "$DIST/incy-rs.exe"
cp "target/$TARGET/release/vpn-cli.exe" "$DIST/incy-vpn.exe"

if [ -z "$SINGBOX_VERSION" ]; then
    SINGBOX_VERSION=$(curl -fsSL https://api.github.com/repos/SagerNet/sing-box/releases/latest \
        | python3 -c "import sys,json; print(json.load(sys.stdin)['tag_name'].lstrip('v'))")
fi

CACHE_DIR=".cache"
SB_ZIP="$CACHE_DIR/sing-box-$SINGBOX_VERSION-windows-amd64.zip"
mkdir -p "$CACHE_DIR"
if [ ! -f "$SB_ZIP" ]; then
    echo "Скачиваю sing-box $SINGBOX_VERSION для Windows…"
    curl -fL -o "$SB_ZIP" \
        "https://github.com/SagerNet/sing-box/releases/download/v$SINGBOX_VERSION/sing-box-$SINGBOX_VERSION-windows-amd64.zip"
fi

python3 - "$SB_ZIP" "$DIST" <<'PY'
import sys, zipfile, os
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(src) as z:
    for name in z.namelist():
        base = os.path.basename(name)
        if base.lower() in ("sing-box.exe", "wintun.dll", "libcronet.dll"):
            with z.open(name) as f, open(os.path.join(dst, base), "wb") as out:
                out.write(f.read())
            print("извлечено:", base)
PY

if [ ! -f "$DIST/wintun.dll" ]; then
    WINTUN_ZIP="$CACHE_DIR/wintun-0.14.1.zip"
    if [ ! -f "$WINTUN_ZIP" ]; then
        echo "Скачиваю wintun.dll (wintun.net)…"
        curl -fL -o "$WINTUN_ZIP" "https://www.wintun.net/builds/wintun-0.14.1.zip"
    fi
    python3 - "$WINTUN_ZIP" "$DIST" <<'PY2'
import sys, zipfile, os
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(src) as z:
    names = z.namelist()
    for name in names:
        low = name.lower()
        if low.endswith("/amd64/wintun.dll") or low == "wintun.dll":
            with z.open(name) as f, open(os.path.join(dst, "wintun.dll"), "wb") as out:
                out.write(f.read())
            print("извлечено: wintun.dll из", name)
            break
PY2
fi

for f in sing-box.exe wintun.dll; do
    [ -f "$DIST/$f" ] || { echo "В дистрибутиве нет $f" >&2; exit 1; }
done

cat > "$DIST/README.txt" <<'EOF'
INCY RS для Windows
===================

Запуск: incy-rs.exe (GUI), импортируйте ссылку или URL подписки.
CLI:   incy-vpn.exe parse|sub|config|test|daemon ...

Ядро sing-box.exe и wintun.dll лежат рядом с исполняемыми файлами.
Системный прокси настраивается в реестре Windows автоматически.
TUN-режим требует запуск от имени администратора (wintun.dll).

Ссылки:
  https://github.com/SagerNet/sing-box
EOF

if command -v zip >/dev/null 2>&1; then
    rm -f "$ZIP"
    (cd dist && zip -qr "incy-rs-windows-x64.zip" "incy-rs-windows-x64")
else
    python3 - "$DIST" "$ZIP" <<'PY'
import sys, zipfile, os
src, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for root, _, files in os.walk(src):
        for f in files:
            p = os.path.join(root, f)
            z.write(p, os.path.relpath(p, os.path.dirname(src)))
PY
fi

ls -lh "$ZIP"
sha256sum "$ZIP"
