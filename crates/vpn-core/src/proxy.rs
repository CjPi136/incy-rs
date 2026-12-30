use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::Command;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SavedProxy {
    pub backend: String,
    pub data: Value,
}

#[cfg(unix)]
fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("{cmd} failed: {err}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(unix)]
fn exists(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|p| {
                let full = p.join(cmd);
                full.is_file()
            })
        })
        .unwrap_or(false)
}

#[cfg(unix)]
const KDE_KEYS: [&str; 6] = [
    "ProxyType",
    "httpProxy",
    "httpsProxy",
    "socksProxy",
    "ftpProxy",
    "NoProxyFor",
];

#[cfg(unix)]
fn kde_read(app: &str, key: &str) -> Result<Option<String>, String> {
    let out = Command::new(app)
        .args([
            "--file",
            "kioslaverc",
            "--group",
            "Proxy Settings",
            "--key",
            key,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Ok(None);
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(s))
    }
}

#[cfg(unix)]
fn kde_write(file: &str, key: &str, val: &str) -> Result<(), String> {
    if exists("kwriteconfig6") {
        run(
            "kwriteconfig6",
            &[
                "--file",
                file,
                "--group",
                "Proxy Settings",
                "--key",
                key,
                val,
            ],
        )?;
    } else if exists("kwriteconfig5") {
        run(
            "kwriteconfig5",
            &[
                "--file",
                file,
                "--group",
                "Proxy Settings",
                "--key",
                key,
                val,
            ],
        )?;
    } else {
        return Err("kwriteconfig не найден".into());
    }
    Ok(())
}

#[cfg(unix)]
fn kde_delete(file: &str, key: &str) {
    if exists("kwriteconfig6") {
        let _ = run(
            "kwriteconfig6",
            &[
                "--file",
                file,
                "--group",
                "Proxy Settings",
                "--key",
                key,
                "--delete",
            ],
        );
    } else if exists("kwriteconfig5") {
        let _ = run(
            "kwriteconfig5",
            &[
                "--file",
                file,
                "--group",
                "Proxy Settings",
                "--key",
                key,
                "--delete",
            ],
        );
    }
}

#[cfg(unix)]
fn kde_notify() {
    let candidates: [(&str, &[&str]); 4] = [
        (
            "qdbus6",
            &[
                "org.kde.KIO.Scheduler",
                "/KIO/Scheduler",
                "reparseSlaveConfiguration",
            ],
        ),
        (
            "qdbus",
            &[
                "org.kde.KIO.Scheduler",
                "/KIO/Scheduler",
                "reparseSlaveConfiguration",
            ],
        ),
        (
            "qdbus6",
            &["org.kde.kio", "/KIO/Scheduler", "reparseSlaveConfiguration"],
        ),
        (
            "qdbus",
            &["org.kde.kio", "/KIO/Scheduler", "reparseSlaveConfiguration"],
        ),
    ];
    for (cmd, args) in candidates {
        if !exists(cmd) {
            continue;
        }
        if let Ok(out) = Command::new(cmd).args(args).output() {
            if out.status.success() {
                return;
            }
        }
    }
}

#[cfg(unix)]
fn enable_kde(port: u16) -> Result<SavedProxy, String> {
    let reader = if exists("kreadconfig6") {
        "kreadconfig6"
    } else if exists("kreadconfig5") {
        "kreadconfig5"
    } else {
        ""
    };
    let mut prev = serde_json::Map::new();
    if !reader.is_empty() {
        for k in KDE_KEYS {
            if let Ok(Some(v)) = kde_read(reader, k) {
                prev.insert(k.to_string(), Value::String(v));
            }
        }
    }
    let proxy = format!("http://127.0.0.1:{port}/");
    let socks = format!("socks://127.0.0.1:{port}/");
    kde_write("kioslaverc", "ProxyType", "1")?;
    kde_write("kioslaverc", "httpProxy", &proxy)?;
    kde_write("kioslaverc", "httpsProxy", &proxy)?;
    kde_write("kioslaverc", "ftpProxy", &proxy)?;
    kde_write("kioslaverc", "socksProxy", &socks)?;
    kde_write("kioslaverc", "NoProxyFor", "localhost,127.0.0.1,::1")?;
    if exists("kwriteconfig6") {
        let _ = run(
            "kwriteconfig6",
            &[
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                "ReversedException",
                "false",
            ],
        );
    }
    kde_notify();
    Ok(SavedProxy {
        backend: "kde".into(),
        data: Value::Object(prev),
    })
}

#[cfg(unix)]
fn restore_kde(data: &Value) -> Result<(), String> {
    let prev = data.as_object().cloned().unwrap_or_default();
    for k in KDE_KEYS {
        match prev.get(k).and_then(|v| v.as_str()) {
            Some(v) if !v.is_empty() => kde_write("kioslaverc", k, v)?,
            _ => kde_delete("kioslaverc", k),
        }
    }
    kde_notify();
    Ok(())
}

#[cfg(unix)]
fn gsettings_available() -> bool {
    if !exists("gsettings") {
        return false;
    }
    Command::new("gsettings")
        .args(["get", "org.gnome.system.proxy", "mode"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn enable_gsettings(port: u16) -> Result<SavedProxy, String> {
    let mut prev = serde_json::Map::new();
    for (schema, key) in [
        ("org.gnome.system.proxy", "mode"),
        ("org.gnome.system.proxy.http", "host"),
        ("org.gnome.system.proxy.http", "port"),
        ("org.gnome.system.proxy.https", "host"),
        ("org.gnome.system.proxy.https", "port"),
        ("org.gnome.system.proxy.socks", "host"),
        ("org.gnome.system.proxy.socks", "port"),
    ] {
        if let Ok(out) = Command::new("gsettings")
            .args(["get", schema, key])
            .output()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            prev.insert(format!("{schema}|{key}"), Value::String(s));
        }
    }
    let set = |schema: &str, key: &str, val: &str| -> Result<(), String> {
        run("gsettings", &["set", schema, key, val]).map(|_| ())
    };
    set("org.gnome.system.proxy", "mode", "manual")?;
    set("org.gnome.system.proxy.http", "host", "127.0.0.1")?;
    set("org.gnome.system.proxy.http", "port", &port.to_string())?;
    set("org.gnome.system.proxy.https", "host", "127.0.0.1")?;
    set("org.gnome.system.proxy.https", "port", &port.to_string())?;
    set("org.gnome.system.proxy.socks", "host", "127.0.0.1")?;
    set("org.gnome.system.proxy.socks", "port", &port.to_string())?;
    Ok(SavedProxy {
        backend: "gsettings".into(),
        data: Value::Object(prev),
    })
}

#[cfg(unix)]
fn restore_gsettings(data: &Value) -> Result<(), String> {
    if let Some(prev) = data.as_object() {
        for (k, v) in prev {
            if let Some((schema, key)) = k.split_once('|') {
                if let Some(val) = v.as_str() {
                    let _ = run("gsettings", &["set", schema, key, val]);
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
const WIN_PROXY_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";

#[cfg(windows)]
fn win_cmd(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("reg")
        .args(args)
        .creation_flags(0x08000000)
        .output()
        .map_err(|e| format!("reg: {e}"))
}

#[cfg(windows)]
fn win_query(name: &str) -> Option<String> {
    let out = win_cmd(&["query", WIN_PROXY_KEY, "/v", name]).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with(name) {
            let mut parts = line.split_whitespace();
            let _name = parts.next()?;
            let _kind = parts.next()?;
            let val = parts.collect::<Vec<_>>().join(" ");
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

#[cfg(windows)]
fn win_set_sz(name: &str, val: &str) -> Result<(), String> {
    let out = win_cmd(&[
        "add",
        WIN_PROXY_KEY,
        "/v",
        name,
        "/t",
        "REG_SZ",
        "/d",
        val,
        "/f",
    ])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg add {name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(windows)]
fn win_set_dword(name: &str, val: u32) -> Result<(), String> {
    let val = val.to_string();
    let out = win_cmd(&[
        "add",
        WIN_PROXY_KEY,
        "/v",
        name,
        "/t",
        "REG_DWORD",
        "/d",
        &val,
        "/f",
    ])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg add {name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(windows)]
fn win_delete(name: &str) {
    let _ = win_cmd(&["delete", WIN_PROXY_KEY, "/v", name, "/f"]);
}

#[cfg(windows)]
fn wininet_refresh() {
    #[link(name = "wininet")]
    extern "system" {
        fn InternetSetOptionW(
            h_internet: *mut std::ffi::c_void,
            dw_option: u32,
            lp_buffer: *mut std::ffi::c_void,
            dw_buffer_length: u32,
        ) -> i32;
    }
    const INTERNET_OPTION_REFRESH: u32 = 37;
    const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
    unsafe {
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
}

#[cfg(windows)]
fn enable_windows(port: u16) -> Result<SavedProxy, String> {
    let prev = json!({
        "ProxyEnable": win_query("ProxyEnable"),
        "ProxyServer": win_query("ProxyServer"),
        "ProxyOverride": win_query("ProxyOverride"),
    });
    let server = format!("http=127.0.0.1:{port};https=127.0.0.1:{port};socks=127.0.0.1:{port}");
    win_set_sz("ProxyServer", &server)?;
    win_set_sz("ProxyOverride", "localhost;127.0.0.1;::1;<local>")?;
    win_set_dword("ProxyEnable", 1)?;
    wininet_refresh();
    Ok(SavedProxy {
        backend: "windows".into(),
        data: prev,
    })
}

#[cfg(windows)]
fn restore_windows(data: &Value) -> Result<(), String> {
    let obj = data.as_object().cloned().unwrap_or_default();
    if let Some(v) = obj.get("ProxyServer").and_then(|v| v.as_str()) {
        win_set_sz("ProxyServer", v)?;
    } else {
        win_delete("ProxyServer");
    }
    if let Some(v) = obj.get("ProxyOverride").and_then(|v| v.as_str()) {
        win_set_sz("ProxyOverride", v)?;
    } else {
        win_delete("ProxyOverride");
    }
    if let Some(v) = obj.get("ProxyEnable").and_then(|v| v.as_str()) {
        let n = v.strip_prefix("0x").unwrap_or(v);
        let val = u32::from_str_radix(n, 16).unwrap_or(0);
        win_set_dword("ProxyEnable", val)?;
    } else {
        win_delete("ProxyEnable");
    }
    wininet_refresh();
    Ok(())
}

#[cfg(unix)]
pub fn is_available() -> bool {
    (exists("kwriteconfig6") || exists("kwriteconfig5")) || gsettings_available()
}

#[cfg(windows)]
pub fn is_available() -> bool {
    true
}

#[cfg(not(any(unix, windows)))]
pub fn is_available() -> bool {
    false
}

#[cfg(unix)]
pub fn enable(port: u16) -> Result<SavedProxy, String> {
    if exists("kwriteconfig6") || exists("kwriteconfig5") {
        return enable_kde(port);
    }
    if gsettings_available() {
        return enable_gsettings(port);
    }
    Err("не найден поддерживаемый способ настройки системного прокси (KDE/GNOME)".into())
}

#[cfg(windows)]
pub fn enable(port: u16) -> Result<SavedProxy, String> {
    enable_windows(port)
}

#[cfg(not(any(unix, windows)))]
pub fn enable(_port: u16) -> Result<SavedProxy, String> {
    Err("системный прокси на этой ОС не поддерживается".into())
}

#[cfg(unix)]
pub fn restore(saved: &SavedProxy) -> Result<(), String> {
    match saved.backend.as_str() {
        "kde" => restore_kde(&saved.data),
        "gsettings" => restore_gsettings(&saved.data),
        other => Err(format!("неизвестный backend прокси: {other}")),
    }
}

#[cfg(windows)]
pub fn restore(saved: &SavedProxy) -> Result<(), String> {
    match saved.backend.as_str() {
        "windows" => restore_windows(&saved.data),
        other => Err(format!("неизвестный backend прокси: {other}")),
    }
}

#[cfg(not(any(unix, windows)))]
pub fn restore(_saved: &SavedProxy) -> Result<(), String> {
    Err("системный прокси на этой ОС не поддерживается".into())
}

pub fn describe(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

pub fn status_json() -> Value {
    json!({ "available": is_available() })
}
