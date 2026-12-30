param(
    [string]$SingBoxVersion = "",
    [string]$SingBoxDir = ""
)

$ErrorActionPreference = "Stop"
Set-Location (Resolve-Path "$PSScriptRoot\..\..")

cargo build -p vpn-ui -p vpn-cli --release

$dist = "dist\incy-rs-windows-x64"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force -Path $dist | Out-Null

Copy-Item "target\release\vpn-ui.exe" "$dist\incy-rs.exe"
Copy-Item "target\release\vpn-cli.exe" "$dist\incy-vpn.exe"

if ($SingBoxDir -and (Test-Path "$SingBoxDir\sing-box.exe")) {
    Copy-Item "$SingBoxDir\sing-box.exe" "$dist\sing-box.exe"
    if (Test-Path "$SingBoxDir\wintun.dll") { Copy-Item "$SingBoxDir\wintun.dll" "$dist\wintun.dll" }
} else {
    if (-not $SingBoxVersion) {
        $rel = Invoke-RestMethod "https://api.github.com/repos/SagerNet/sing-box/releases/latest"
        $SingBoxVersion = $rel.tag_name.TrimStart("v")
    }
    $cache = ".cache"
    New-Item -ItemType Directory -Force -Path $cache | Out-Null
    $zip = "$cache\sing-box-$SingBoxVersion-windows-amd64.zip"
    if (-not (Test-Path $zip)) {
        $url = "https://github.com/SagerNet/sing-box/releases/download/v$SingBoxVersion/sing-box-$SingBoxVersion-windows-amd64.zip"
        Write-Host "Downloading $url"
        Invoke-WebRequest -Uri $url -OutFile $zip
    }
    $tmp = "$cache\sing-box-win-extract"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive -Path $zip -DestinationPath $tmp
    Get-ChildItem -Path $tmp -Recurse -Include "sing-box.exe", "*.dll" |
        ForEach-Object { Copy-Item $_.FullName "$dist\$($_.Name)" }
}

if (-not (Test-Path "$dist\wintun.dll")) {
    $winZip = ".cache\wintun-0.14.1.zip"
    if (-not (Test-Path $winZip)) {
        Invoke-WebRequest -Uri "https://www.wintun.net/builds/wintun-0.14.1.zip" -OutFile $winZip
    }
    $winTmp = ".cache\wintun-extract"
    if (Test-Path $winTmp) { Remove-Item -Recurse -Force $winTmp }
    Expand-Archive -Path $winZip -DestinationPath $winTmp
    $dll = Get-ChildItem -Path $winTmp -Recurse -Filter "wintun.dll" |
        Where-Object { $_.FullName -match "amd64" } | Select-Object -First 1
    if (-not $dll) { $dll = Get-ChildItem -Path $winTmp -Recurse -Filter "wintun.dll" | Select-Object -First 1 }
    if ($dll) { Copy-Item $dll.FullName "$dist\wintun.dll" }
}

foreach ($f in "sing-box.exe", "wintun.dll") {
    if (-not (Test-Path "$dist\$f")) { throw "Не найден $f в дистрибутиве" }
}

@"
INCY RS для Windows
===================

Запуск: incy-rs.exe (GUI), импортируйте ссылку или URL подписки.
CLI:   incy-vpn.exe parse|sub|config|test|daemon ...

Ядро sing-box.exe и wintun.dll лежат рядом с исполняемыми файлами.
Системный прокси настраивается в реестре Windows автоматически.
TUN-режим требует запуск от имени администратора (wintun.dll).
"@ | Set-Content -Encoding UTF8 "$dist\README.txt"

$archive = "dist\incy-rs-windows-x64.zip"
if (Test-Path $archive) { Remove-Item -Force $archive }
Compress-Archive -Path $dist -DestinationPath $archive
Get-Item $archive | Format-List Name, Length
