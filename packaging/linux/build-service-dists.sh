#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

./packaging/linux/build-dist.sh

BASE=dist/incy-rs-linux-x64

build_systemd() {
    local dir="dist/incy-rs-linux-systemd-x64"
    local tar="dist/incy-rs-linux-systemd-x64.tar.gz"
    rm -rf "$dir"
    mkdir -p "$dir/systemd"
    cp -a "$BASE/incy-rs" "$BASE/incy-vpn" "$BASE/sing-box" \
        "$BASE/incy-rs.desktop" "$BASE/incy-rs.svg" "$dir/"
    cp -a packaging/systemd/incy-rs.service.in packaging/systemd/install.sh \
        packaging/systemd/README.md "$dir/systemd/"
    cat > "$dir/README.txt" <<'EOF'
INCY RS для Linux x64 (systemd)
===============================

Установка сервиса:
  sudo install -m755 incy-vpn /usr/local/bin/incy-vpn
  sudo install -m755 sing-box /usr/local/bin/sing-box
  sudo ./systemd/install.sh --user "$USER" --args "--server 1"

Файл подписки:
  echo 'https://provider/sub/...' | sudo tee /etc/incy-rs/subscription.txt
  sudo chmod 600 /etc/incy-rs/subscription.txt
  sudo ./systemd/install.sh --user "$USER" --sub-file /etc/incy-rs/subscription.txt

GUI запускается из каталога: ./incy-rs
CLI:                        ./incy-vpn parse|sub|config|test|daemon ...

Управление:
  systemctl status incy-rs
  systemctl restart incy-rs
  journalctl -u incy-rs -f
EOF
    chmod +x "$dir/systemd/install.sh"
    tar -czf "$tar" -C dist "incy-rs-linux-systemd-x64"
    ls -lh "$tar"
    sha256sum "$tar"
}

build_runit() {
    local dir="dist/incy-rs-linux-runit-x64"
    local tar="dist/incy-rs-linux-runit-x64.tar.gz"
    rm -rf "$dir"
    mkdir -p "$dir/runit"
    cp -a "$BASE/incy-rs" "$BASE/incy-vpn" "$BASE/sing-box" \
        "$BASE/incy-rs.desktop" "$BASE/incy-rs.svg" "$dir/"
    cp -a packaging/runit/. "$dir/runit/"
    cat > "$dir/README.txt" <<'EOF'
INCY RS для Linux x64 (runit)
=============================

Установка сервиса:
  sudo install -m755 incy-vpn /usr/local/bin/incy-vpn
  sudo install -m755 sing-box /usr/local/bin/sing-box
  sudo ./runit/install.sh --user "$USER" --args "--server 1"

Файл подписки:
  echo 'https://provider/sub/...' | sudo tee /etc/incy-rs/subscription.txt
  sudo chmod 600 /etc/incy-rs/subscription.txt
  sudo ./runit/install.sh --user "$USER" --sub-file /etc/incy-rs/subscription.txt

GUI запускается из каталога: ./incy-rs
CLI:                        ./incy-vpn parse|sub|config|test|daemon ...

Управление:
  sv status incy-rs
  sv restart incy-rs
  tail -f /var/log/incy-rs/current
EOF
    chmod +x "$dir/runit/install.sh"
    tar -czf "$tar" -C dist "incy-rs-linux-runit-x64"
    ls -lh "$tar"
    sha256sum "$tar"
}

build_systemd
build_runit
