#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
SERVICE_NAME=incy-rs
UNIT_PATH=/etc/systemd/system/$SERVICE_NAME.service
CONF_DIR=/etc/incy-rs
CONF_FILE=$CONF_DIR/systemd.conf

INCY_USER=${INCY_USER:-${SUDO_USER:-$(id -un)}}
INCY_HOME=""
INCY_BIN=/usr/local/bin/incy-vpn
INCY_ARGS=""
INCY_SUB_FILE=""
FORCE=0
START=1

usage() {
    cat <<EOF
Использование: sudo $0 [опции]
  --user <имя>         пользователь для запуска демона (по умолчанию SUDO_USER)
  --home <путь>        домашний каталог пользователя (по умолчанию из /etc/passwd)
  --bin <путь>         путь к incy-vpn (по умолчанию /usr/local/bin/incy-vpn)
  --args "<аргументы>" дополнительные аргументы daemon (например: --server 1)
  --sub-file <файл>    файл со ссылкой/URL подписки
  --force              перезаписать $CONF_FILE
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
INCY_UID=$(id -u "$INCY_USER")
INCY_GROUP=$(id -gn "$INCY_USER")
if [ -z "$INCY_HOME" ]; then
    INCY_HOME=$(getent passwd "$INCY_USER" | cut -d: -f6)
fi

if [ ! -x "$INCY_BIN" ]; then
    echo "Предупреждение: $INCY_BIN не найден или не исполняемый." >&2
    echo "Установите его: sudo install -m755 incy-vpn /usr/local/bin/incy-vpn" >&2
fi
if ! command -v systemctl >/dev/null 2>&1; then
    echo "Предупреждение: systemctl не найден (нужен systemd)." >&2
fi

mkdir -p "$CONF_DIR"
if [ "$FORCE" -eq 1 ] || [ ! -f "$CONF_FILE" ]; then
    FULL_ARGS=$INCY_ARGS
    if [ -n "$INCY_SUB_FILE" ]; then
        FULL_ARGS="$FULL_ARGS --sub-file $INCY_SUB_FILE"
    fi
    cat > "$CONF_FILE" <<EOF
INCY_ARGS="$FULL_ARGS"
EOF
    chmod 644 "$CONF_FILE"
    echo "Записан конфиг: $CONF_FILE"
else
    echo "Конфиг уже существует: $CONF_FILE (используйте --force для перезаписи)"
fi

if [ -n "$INCY_SUB_FILE" ]; then
    if [ ! -r "$INCY_SUB_FILE" ]; then
        echo "Предупреждение: файл подписки не найден: $INCY_SUB_FILE" >&2
    else
        chmod 600 "$INCY_SUB_FILE" 2>/dev/null || true
    fi
fi

sed \
    -e "s|@INCY_USER@|$INCY_USER|g" \
    -e "s|@INCY_GROUP@|$INCY_GROUP|g" \
    -e "s|@INCY_UID@|$INCY_UID|g" \
    -e "s|@INCY_HOME@|$INCY_HOME|g" \
    -e "s|@INCY_BIN@|$INCY_BIN|g" \
    "$SCRIPT_DIR/incy-rs.service.in" > "$UNIT_PATH"
chmod 644 "$UNIT_PATH"
echo "Установлен unit: $UNIT_PATH"

if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload
    systemctl enable "$SERVICE_NAME.service" >/dev/null 2>&1 || true
    if [ "$START" -eq 1 ]; then
        systemctl restart "$SERVICE_NAME.service"
        systemctl --no-pager --full status "$SERVICE_NAME.service" || true
    fi
fi

cat <<EOF

Готово. Управление:
  systemctl status $SERVICE_NAME
  systemctl restart $SERVICE_NAME
  systemctl stop $SERVICE_NAME
  journalctl -u $SERVICE_NAME -f
EOF
