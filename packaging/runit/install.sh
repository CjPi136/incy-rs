#!/bin/sh
# Установка runit-сервиса INCY RS (Void Linux, Artix runit и др.)
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
SERVICE_NAME=incy-rs
SV_DIR=/etc/sv
SERVICE_DIR=/var/service
CONF_DIR=/etc/incy-rs

INCY_USER=${INCY_USER:-${SUDO_USER:-$(id -un)}}
INCY_HOME=""
INCY_BIN=/usr/local/bin/incy-vpn
INCY_ARGS=""
INCY_SUB_FILE=""
START=1
FORCE=0

usage() {
    cat <<EOF
Использование: sudo $0 [опции]
  --user <имя>         пользователь для запуска демона (по умолчанию SUDO_USER)
  --home <путь>        домашний каталог пользователя (по умолчанию из /etc/passwd)
  --bin <путь>         путь к incy-vpn (по умолчанию /usr/local/bin/incy-vpn)
  --args "<аргументы>" дополнительные аргументы daemon (например: --server 1)
  --sub-file <файл>    файл со ссылкой/URL подписки
  --service-dir <путь> каталог включённых сервисов (по умолчанию /var/service)
  --force              перезаписать /etc/incy-rs/conf
  --no-start           не запускать сервис сразу
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --user) INCY_USER=$2; shift 2 ;;
        --home) INCY_HOME=$2; shift 2 ;;
        --bin) INCY_BIN=$2; shift 2 ;;
        --args) INCY_ARGS=$2; shift 2 ;;
        --sub-file) INCY_SUB_FILE=$2; shift 2 ;;
        --service-dir) SERVICE_DIR=$2; shift 2 ;;
        --force) FORCE=1; shift ;;
        --no-start) START=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Неизвестная опция: $1" >&2; usage; exit 2 ;;
    esac
done

if [ "$(id -u)" -ne 0 ]; then
    echo "Запустите через sudo: sudo $0 ..." >&2
    exit 1
fi

if ! id "$INCY_USER" >/dev/null 2>&1; then
    echo "Пользователь не найден: $INCY_USER" >&2
    exit 1
fi
if [ -z "$INCY_HOME" ]; then
    INCY_HOME=$(getent passwd "$INCY_USER" | cut -d: -f6)
fi

if [ ! -x "$INCY_BIN" ]; then
    echo "Предупреждение: $INCY_BIN не найден или не исполняемый." >&2
    echo "Установите его: ./install.sh (из корня репозитория) или поправьте --bin." >&2
fi

for cmd in chpst sv; do
    command -v "$cmd" >/dev/null 2>&1 || echo "Предупреждение: команда $cmd не найдена (нужен пакет runit)." >&2
done

mkdir -p "$SV_DIR/$SERVICE_NAME/log" "$CONF_DIR" /var/log/incy-rs
install -m755 "$SCRIPT_DIR/incy-rs/run" "$SV_DIR/$SERVICE_NAME/run"
install -m755 "$SCRIPT_DIR/incy-rs/log/run" "$SV_DIR/$SERVICE_NAME/log/run"
install -m755 "$SCRIPT_DIR/incy-rs/finish" "$SV_DIR/$SERVICE_NAME/finish"

if [ "$FORCE" -eq 1 ] || [ ! -f "$CONF_DIR/conf" ]; then
    sed \
        -e "s|^INCY_USER=.*|INCY_USER=$INCY_USER|" \
        -e "s|^INCY_HOME=.*|INCY_HOME=$INCY_HOME|" \
        -e "s|^INCY_BIN=.*|INCY_BIN=$INCY_BIN|" \
        "$SCRIPT_DIR/incy-rs/conf/conf" > "$CONF_DIR/conf"
    if [ -n "$INCY_ARGS" ]; then
        sed -i "s|^INCY_ARGS=.*|INCY_ARGS=\"$INCY_ARGS\"|" "$CONF_DIR/conf"
    fi
    if [ -n "$INCY_SUB_FILE" ]; then
        echo "INCY_SUB_FILE=$INCY_SUB_FILE" >> "$CONF_DIR/conf"
    fi
    chmod 644 "$CONF_DIR/conf"
    echo "Записан конфиг: $CONF_DIR/conf"
else
    echo "Конфиг уже существует: $CONF_DIR/conf (используйте --force для перезаписи)"
fi

if [ -n "$INCY_SUB_FILE" ]; then
    if [ ! -r "$INCY_SUB_FILE" ]; then
        echo "Предупреждение: файл подписки не найден: $INCY_SUB_FILE" >&2
    else
        chmod 600 "$INCY_SUB_FILE" 2>/dev/null || true
    fi
fi

if [ -d "$SERVICE_DIR" ]; then
    ln -sfn "$SV_DIR/$SERVICE_NAME" "$SERVICE_DIR/$SERVICE_NAME"
    echo "Сервис включён: $SERVICE_DIR/$SERVICE_NAME -> $SV_DIR/$SERVICE_NAME"
else
    echo "Каталог $SERVICE_DIR не найден. Создайте симлинк вручную:" >&2
    echo "  ln -s $SV_DIR/$SERVICE_NAME /var/service/$SERVICE_NAME" >&2
fi

if [ "$START" -eq 1 ]; then
    if command -v sv >/dev/null 2>&1; then
        sv up "$SERVICE_NAME" 2>/dev/null || true
        sleep 1
        sv status "$SERVICE_NAME" 2>/dev/null || true
    fi
fi

cat <<EOF

Готово. Управление:
  sv status $SERVICE_NAME
  sv restart $SERVICE_NAME
  sv down $SERVICE_NAME
  tail -f /var/log/incy-rs/current
EOF
