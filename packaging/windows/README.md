# INCY RS для Windows

Поддерживается нативная сборка под Windows x64 и кросс-сборка с Linux.

## Нативный билд (Windows)

Нужны Rust (MSVC toolchain), Visual Studio Build Tools и PowerShell 5+.

```powershell
.\packaging\windows\build.ps1
```

Скрипт соберёт `incy-rs.exe` (GUI) и `incy-vpn.exe` (CLI), скачает актуальный
`sing-box.exe` + `wintun.dll` и упакует всё в `dist\incy-rs-windows-x64.zip`.
Можно указать готовый каталог sing-box: `-SingBoxDir C:\path\to\singbox`.

## Кросс-сборка с Linux

```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin   # или prebuilt-бинарник с GitHub
./packaging/windows/build-cross.sh
```

Нужны `clang`, `lld-link`, `llvm-lib`, `llvm-rc` и Python 3 для распаковки.

## Что реализовано

- GUI (Slint) и CLI собираются под `x86_64-pc-windows-msvc`.
- Системный прокси включается через реестр
  (`HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`)
  и обновляется через WinINet `InternetSetOptionW`; прежние значения сохраняются
  и восстанавливаются при отключении.
- `sing-box` при отсутствии скачивается автоматически: распаковываются
  `sing-box.exe` и `wintun.dll`.
- TUN-режим работает при запуске от имени администратора (проверка `net session`).
- `incy-vpn daemon` доступен и на Windows (автопереподключение).
