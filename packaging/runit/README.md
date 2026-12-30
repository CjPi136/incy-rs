# INCY RS под runit

Сервис запускает headless-демон `incy-vpn daemon` от имени обычного пользователя
(через `chpst`), поэтому ему доступны `~/.config/incy-rs` и `~/.local/share/incy-rs`.

## Установка (Void Linux / Artix runit)

```bash
# 1. Соберите и установите бинарники (incy-rs кладётся в ~/.local/bin,
#    для системного сервиса положите incy-vpn в /usr/local/bin)
cargo build -p vpn-cli --release
sudo install -m755 target/release/vpn-cli /usr/local/bin/incy-vpn

# 2. Установите сервис
sudo packaging/runit/install.sh --user "$USER" --args "--server 1"
```

Если подписка ещё не импортирована, укажите файл со ссылкой:

```bash
echo 'https://provider/sub/...' | sudo tee /etc/incy-rs/subscription.txt
sudo chmod 600 /etc/incy-rs/subscription.txt
sudo packaging/runit/install.sh --user "$USER" --sub-file /etc/incy-rs/subscription.txt
```

## Настройка

Файл `/etc/incy-rs/conf`:

```sh
INCY_USER=mogger
INCY_HOME=/home/mogger
INCY_BIN=/usr/local/bin/incy-vpn
INCY_ARGS="--server 1"
INCY_SUB_FILE=/etc/incy-rs/subscription.txt
```

Аргументы `incy-vpn daemon`:

- `--sub <URL>` / `--sub-file <файл>` — импорт или обновление подписки при старте;
- `--link <ссылка>` — импорт одиночной ссылки;
- `--server <id|имя|номер>` — выбор сервера (номер с 1);
- `--port <порт>` — локальный mixed-порт (по умолчанию 2080);
- `--tun` — TUN-режим (нужен `cap_net_admin` для sing-box; `pkexec` в сервисе недоступен,
  выдайте capability заранее: `sudo setcap cap_net_admin+ep ~/.local/share/incy-rs/bin/sing-box`);
- `--system-proxy` — включить системный прокси (KDE/GNOME; по умолчанию выключен);
- `--refresh` — обновить все подписки при старте.

Демон сам переподключается при падении ядра, а по `SIGTERM` (`sv down`) корректно
останавливает `sing-box` и восстанавливает системный прокси.

## Управление

```bash
sv status incy-rs
sv restart incy-rs
sv down incy-rs
tail -f /var/log/incy-rs/current
```

## Удаление

```bash
sudo sv down incy-rs
sudo rm -f /var/service/incy-rs
sudo rm -rf /etc/sv/incy-rs /etc/incy-rs /var/log/incy-rs
```
