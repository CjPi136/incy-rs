<p align="center">
  <img src="assets/incy-rs.svg" width="112" alt="INCY RS">
</p>

<h1 align="center">INCY RS</h1>

<p align="center">
  Лёгкий VPN-клиент на Rust + Slint в стиле INCY: near-black интерфейс с lime-акцентами,<br>
  автоподхват ссылок из буфера обмена, подписки и поддержка популярных протоколов.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-c8ff3d?style=for-the-badge" alt="MIT"></a>
  <img src="https://img.shields.io/badge/Rust-2021-000000?style=for-the-badge&logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/Slint-1.19-2379f4?style=for-the-badge" alt="Slint">
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows-c8ff3d?style=for-the-badge" alt="Platforms">
</p>

---

## Возможности

- **Ссылки и подписки:** `incy://crypt1/...`, `vless://`, `vmess://`, `trojan://`, `ss://`,
  `hysteria2://`, `socks://`, `wireguard://`, а также URL подписок и сырые body-ответы.
- **Автоимпорт из буфера обмена** и автоподключение к первому/выбранному серверу.
- **Подписки:** обновление по расписанию, трафик, срок действия, объявления.
- **Ядро `sing-box`** запускается отдельным процессом и автоматически скачивается при отсутствии.
- **Системный прокси:** KDE / GNOME через `kwriteconfig` / `gsettings`, Windows — через реестр и WinINet.
- **TUN-режим:** Linux — через `cap_net_admin`, Windows — через `wintun.dll` (от администратора).
- **Байпас российских доменов** (`.ru`, `.su`, `.рф` и др.) напрямую.
- **Минимальное потребление памяти:** UI ~26 МБ RSS (software renderer).

## Платформы

| Платформа | GUI | CLI | Особенности |
|-----------|-----|-----|-------------|
| Linux x64 | ✅ | ✅ | KDE/GNOME прокси, TUN через `pkexec setcap`, сервисы **systemd** и **runit** |
| Windows x64 | ✅ | ✅ | системный прокси через реестр, TUN с `wintun.dll` |
| Android | 🚧 | — | экспериментальная обвязка `vpn-android` (JNI + VpnService) |

## Быстрый старт

### Linux

```bash
git clone (https://github.com/CjPi136/incy-rs.git) incy-rs
cd incy-rs
./install.sh
```

Скрипт соберёт release, скачает `sing-box` (если его нет), установит:

- `~/.local/bin/incy-rs` — GUI;
- `~/.local/bin/incy-vpn` — CLI;
- `~/.local/share/incy-rs/bin/sing-box` — ядро;
- ярлык `INCY RS` в меню приложений.

Запуск: `incy-rs` или из меню. Для TUN-режима один раз подтвердите `pkexec setcap cap_net_admin+ep`.

### Linux + systemd

```bash
cargo build -p vpn-cli --release
sudo install -m755 target/release/vpn-cli /usr/local/bin/incy-vpn
sudo install -m755 bin/sing-box /usr/local/bin/sing-box
sudo packaging/systemd/install.sh --user "$USER" --args "--server 1"
```

Подробнее: [`packaging/systemd/README.md`](packaging/systemd/README.md).

### Linux + runit (Void Linux / Artix runit)

```bash
cargo build -p vpn-cli --release
sudo install -m755 target/release/vpn-cli /usr/local/bin/incy-vpn
sudo install -m755 bin/sing-box /usr/local/bin/sing-box
sudo packaging/runit/install.sh --user "$USER" --args "--server 1"
```

Подробнее: [`packaging/runit/README.md`](packaging/runit/README.md).

### Windows

Готовый архив: `dist/incy-rs-windows-x64.zip` (после сборки). Сборка:

```powershell
.\packaging\windows\build.ps1
```

Кросс-сборка с Linux:

```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin   # или prebuilt с GitHub
./packaging/windows/build-cross.sh
```

Подробнее: [`packaging/windows/README.md`](packaging/windows/README.md).

## CLI

```bash
incy-vpn parse 'vless://...'            # разобрать ссылку и показать outbound
incy-vpn sub 'https://provider/sub/...' # проверить подписку
incy-vpn config 'vmess://...'           # сгенерировать конфиг sing-box
incy-vpn test 'vless://...' --port 2080 # проверить реальное подключение
incy-vpn daemon --sub-file /etc/incy-rs/subscription.txt --server 1 --refresh
```

`daemon` — headless-режим для systemd/runit: импортирует подписку, подключается,
переподключается при падении ядра и корректно завершается по `SIGTERM`.

## Сборка из исходников

Нужны Rust (`stable`), системные библиотеки для Slint/winit.

```bash
# Linux
cargo build -p vpn-ui -p vpn-cli --release

# Linux-дистрибутив (tar.gz)
./packaging/linux/build-dist.sh

# Linux-дистрибутивы для systemd и runit (tar.gz)
./packaging/linux/build-service-dists.sh

# Windows-дистрибутив (zip)
./packaging/windows/build-cross.sh
```

### Структура

```
crates/
  vpn-core/     модель, парсинг ссылок/подписок, sing-box конфиг, прокси, backend
  vpn-ui/       GUI на Slint (near-black + lime)
  vpn-cli/      CLI: parse / sub / config / test / daemon
  vpn-android/  JNI-обвязка VpnService (экспериментально)
android/        Gradle-проект Android
packaging/
  systemd/      сервис и установщик для systemd
  runit/        сервис и установщик для runit
  windows/      build.ps1 и кросс-сборка
  linux/        сборка переносимого архива и service-дистрибутивов
assets/         иконка и SVG-логотип
```

## Ограничения

- `sing-box` не поддерживает транспорт XHTTP/splithttp — такие серверы пропускаются с ошибкой.
- AmneziaWG пока не поддержан.
- TUN на Linux требует `cap_net_admin`; на Windows — `wintun.dll` и права администратора.
- Системный прокси на Linux рассчитан на KDE/GNOME; в systemd/runit-сервисах по умолчанию
  выключен (включается флагом `--system-proxy`).

## Лицензия

[MIT](LICENSE)
