# INCY RS под systemd

Сервис запускает headless-демон `incy-vpn daemon` от имени обычного пользователя,
поэтому ему доступны `~/.config/incy-rs` и `~/.local/share/incy-rs`.

## Установка

```bash
sudo install -m755 incy-vpn /usr/local/bin/incy-vpn
sudo install -m755 sing-box /usr/local/bin/sing-box
sudo ./install.sh --user "$USER" --args "--server 1"
```

С файлом подписки:

```bash
echo 'https://provider/sub/...' | sudo tee /etc/incy-rs/subscription.txt
sudo chmod 600 /etc/incy-rs/subscription.txt
sudo ./install.sh --user "$USER" --sub-file /etc/incy-rs/subscription.txt
```

Конфиг сервиса: `/etc/incy-rs/systemd.conf` (`INCY_ARGS="..."`).

Аргументы `incy-vpn daemon`:

- `--sub <URL>` / `--sub-file <файл>` — импорт или обновление подписки при старте;
- `--link <ссылка>` — импорт одиночной ссылки;
- `--server <id|имя|номер>` — выбор сервера (номер с 1);
- `--port <порт>` — локальный mixed-порт (по умолчанию 2080);
- `--tun` — TUN-режим (нужен `cap_net_admin` для sing-box:
  `sudo setcap cap_net_admin+ep /usr/local/bin/sing-box`);
- `--system-proxy` — включить системный прокси (KDE/GNOME; по умолчанию выключен);
- `--refresh` — обновить все подписки при старте.

Демон сам переподключается при падении ядра, а по `SIGTERM` (`systemctl stop`)
корректно останавливает `sing-box` и восстанавливает системный прокси.

## Управление

```bash
systemctl status incy-rs
systemctl restart incy-rs
systemctl stop incy-rs
journalctl -u incy-rs -f
```

## Удаление

```bash
sudo systemctl disable --now incy-rs
sudo rm -f /etc/systemd/system/incy-rs.service /etc/incy-rs/systemd.conf
sudo systemctl daemon-reload
```
