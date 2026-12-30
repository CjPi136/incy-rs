use serde_json::json;
use std::process::Command;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use vpn_core::backend::{ping_server, Backend};
use vpn_core::link::{detect_input, outbound_for_raw, parse_share_link, Detected};
use vpn_core::model::Settings;
use vpn_core::singbox::build_config;

fn usage() {
    eprintln!("vpnctl parse <link>");
    eprintln!("vpnctl sub <url>");
    eprintln!("vpnctl config <link>");
    eprintln!("vpnctl test <link|url> [--url https://api.ipify.org] [--keep]");
    eprintln!("vpnctl daemon [--sub <url>] [--link <link>] [--sub-file <path>]");
    eprintln!("              [--server <id|name|номер>] [--port <port>] [--tun]");
    eprintln!("              [--system-proxy] [--refresh]");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        std::process::exit(2);
    }
    let res = match args[0].as_str() {
        "parse" => cmd_parse(args.get(1).map(|s| s.as_str()).unwrap_or("")),
        "sub" => cmd_sub(args.get(1).map(|s| s.as_str()).unwrap_or("")),
        "config" => cmd_config(args.get(1).map(|s| s.as_str()).unwrap_or("")),
        "test" => cmd_test(&args[1..]),
        "daemon" => cmd_daemon(&args[1..]),
        _ => {
            usage();
            std::process::exit(2);
        }
    };
    if let Err(e) = res {
        eprintln!("Ошибка: {e}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
static DAEMON_STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn daemon_signal(_sig: libc::c_int) {
    DAEMON_STOP.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_daemon_signals() {
    unsafe {
        libc::signal(
            libc::SIGTERM,
            daemon_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            daemon_signal as *const () as libc::sighandler_t,
        );
    }
}

#[cfg(unix)]
fn daemon_stopped() -> bool {
    DAEMON_STOP.load(Ordering::SeqCst)
}

#[cfg(not(unix))]
fn install_daemon_signals() {}

#[cfg(not(unix))]
fn daemon_stopped() -> bool {
    false
}

fn cmd_daemon(args: &[String]) -> Result<(), String> {
    let mut inputs: Vec<String> = Vec::new();
    let mut server_sel: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut tun = false;
    let mut system_proxy = false;
    let mut refresh = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--sub" | "--link" => {
                i += 1;
                let v = args.get(i).ok_or("нужно значение ссылки/URL")?.clone();
                inputs.push(v);
            }
            "--sub-file" => {
                i += 1;
                let path = args.get(i).ok_or("нужен путь к файлу")?;
                let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                for line in text.lines() {
                    let line = line.trim();
                    if !line.is_empty() && !line.starts_with('#') {
                        inputs.push(line.to_string());
                    }
                }
            }
            "--server" => {
                i += 1;
                server_sel = args.get(i).cloned();
            }
            "--port" => {
                i += 1;
                port = args.get(i).and_then(|s| s.parse().ok());
            }
            "--tun" => tun = true,
            "--system-proxy" => system_proxy = true,
            "--refresh" => refresh = true,
            other => return Err(format!("неизвестный аргумент daemon: {other}")),
        }
        i += 1;
    }

    install_daemon_signals();
    let mut backend = Backend::new();
    backend.data.settings.http_port = port.unwrap_or(backend.data.settings.http_port);
    backend.data.settings.tun_mode = tun;
    backend.data.settings.system_proxy = system_proxy;
    backend.save()?;

    for input in &inputs {
        match backend.import_text(input) {
            Ok(outcome) => println!("{}", outcome.describe()),
            Err(e) => eprintln!("Импорт не удался: {e}"),
        }
    }
    if refresh {
        match backend.refresh_all() {
            Ok(msg) => println!("{msg}"),
            Err(e) => eprintln!("Обновление подписок: {e}"),
        }
    }

    if let Some(sel) = server_sel {
        let servers = backend.data.all_servers();
        let by_index = sel
            .parse::<usize>()
            .ok()
            .filter(|n| *n >= 1 && *n <= servers.len())
            .and_then(|n| servers.get(n - 1));
        let found = by_index
            .or_else(|| servers.iter().find(|s| s.id == sel))
            .or_else(|| servers.iter().find(|s| s.name.eq_ignore_ascii_case(&sel)))
            .or_else(|| servers.iter().find(|s| s.name.contains(&sel)))
            .ok_or_else(|| format!("сервер не найден: {sel}"))?;
        let id = found.id.clone();
        backend.select_server(&id)?;
    }

    let snap = backend.snapshot();
    let selected = snap
        .selected_id
        .as_deref()
        .and_then(|id| snap.servers.iter().find(|s| s.id == id))
        .map(|s| format!("{} [{}]", s.name, s.protocol.label()))
        .unwrap_or_else(|| "не выбран".into());
    println!(
        "INCY daemon: сервер {selected}, прокси 127.0.0.1:{}, system_proxy={}, tun={}",
        backend.data.settings.http_port,
        backend.data.settings.system_proxy,
        backend.data.settings.tun_mode
    );

    let mut backoff = 2u64;
    loop {
        if daemon_stopped() {
            break;
        }
        if !backend.is_connected() {
            match backend.connect() {
                Ok(()) => {
                    println!(
                        "Подключено: {}",
                        backend.snapshot().notice.unwrap_or_default()
                    );
                    backoff = 2;
                }
                Err(e) => {
                    eprintln!("Ошибка подключения: {e}");
                    for _ in 0..backoff * 5 {
                        if daemon_stopped() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    backoff = (backoff * 2).min(60);
                    continue;
                }
            }
        }
        for _ in 0..10 {
            if daemon_stopped() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if !daemon_stopped() && !backend.is_connected() {
            eprintln!("Ядро завершилось, переподключаюсь…");
        }
    }
    println!("INCY daemon: остановка…");
    let _ = backend.disconnect();
    Ok(())
}

fn cmd_parse(link: &str) -> Result<(), String> {
    let d = detect_input(link)?;
    match d {
        Detected::Server(raw) => {
            let s = parse_share_link(&raw, "manual", "manual")?;
            let ob = outbound_for_raw(&raw)?;
            let ping = ping_server(&s);
            println!(
                "{} | {} | {} | {} | ping={:?}",
                s.id,
                s.name,
                s.protocol.label(),
                s.detail(),
                ping
            );
            println!("{}", serde_json::to_string_pretty(&ob).unwrap());
        }
        Detected::SubscriptionUrl(u) => println!("SUBSCRIPTION_URL {u}"),
        Detected::Crypt1 { url, name } => println!("CRYPT1 url={url} name={name:?}"),
        Detected::Action(a) => println!("ACTION {a}"),
        Detected::RawBody(_) => println!("RAW_BODY"),
    }
    Ok(())
}

fn cmd_sub(url: &str) -> Result<(), String> {
    let f = vpn_core::sub::fetch_subscription(url)?;
    println!(
        "name={:?} count={} errors={}",
        f.name,
        f.servers.len(),
        f.errors.len()
    );
    for e in &f.errors {
        println!("  skip: {e}");
    }
    println!("info={:?}", f.info);
    for s in f.servers.iter().take(20) {
        println!(
            "  {} | {} | {} | {}",
            s.name,
            s.protocol.label(),
            s.detail(),
            s.id
        );
    }
    Ok(())
}

fn cmd_config(link: &str) -> Result<(), String> {
    let d = detect_input(link)?;
    let raw = match d {
        Detected::Server(r) => r,
        _ => return Err("нужна прямая ссылка на сервер".into()),
    };
    let s = parse_share_link(&raw, "manual", "manual")?;
    let settings = Settings::default();
    let cfg = build_config(&s, &settings, false)?;
    println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
    Ok(())
}

fn cmd_test(args: &[String]) -> Result<(), String> {
    let input = args.first().ok_or("нужна ссылка или URL подписки")?;
    let mut test_url = "https://api.ipify.org".to_string();
    let mut keep = false;
    let mut port_override: Option<u16> = None;
    let mut index: Option<usize> = None;
    let mut try_count = 1usize;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--url" => {
                i += 1;
                test_url = args.get(i).cloned().unwrap_or(test_url);
            }
            "--index" => {
                i += 1;
                index = args.get(i).and_then(|s| s.parse().ok());
            }
            "--try" => {
                i += 1;
                try_count = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(10);
            }
            "--port" => {
                i += 1;
                port_override = args.get(i).and_then(|s| s.parse().ok());
            }
            "--keep" => keep = true,
            _ => {}
        }
        i += 1;
    }
    let mut backend = Backend::new();
    // В тестовом режиме не трогаем системный прокси пользователя.
    backend.data.settings.system_proxy = false;
    backend.data.settings.tun_mode = false;
    if let Some(p) = port_override {
        backend.data.settings.http_port = p;
    }
    let outcome = backend.import_text(input)?;
    println!("{}", outcome.describe());
    let snap = backend.snapshot();
    let servers = snap.servers.clone();
    let start = index.unwrap_or(0);
    let port = backend.data.settings.http_port;
    let proxy = format!("socks5h://127.0.0.1:{port}");
    let mut success = false;
    for attempt in 0..try_count.max(1) {
        let idx = start + attempt;
        let Some(server) = servers.get(idx) else {
            break;
        };
        println!(
            "[{}] {} [{}] {}",
            idx,
            server.name,
            server.protocol.label(),
            server.detail()
        );
        backend.select_server(&server.id)?;
        let t0 = std::time::Instant::now();
        match backend.connect() {
            Ok(()) => println!("  connect ok in {:?}", t0.elapsed()),
            Err(e) => {
                println!("  connect error: {e}");
                backend.disconnect()?;
                continue;
            }
        }
        let snap = backend.snapshot();
        println!("  notice={:?} tun={}", snap.notice, snap.tun_active);
        std::thread::sleep(Duration::from_millis(400));
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "8", "-x", &proxy, &test_url])
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        println!(
            "  curl code={:?} body={:?} err={:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        let ok = out.status.success() && !out.stdout.is_empty();
        if let Some(pid) = backend.pid() {
            if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
                for line in status.lines() {
                    if line.starts_with("VmRSS") || line.starts_with("VmHWM") {
                        println!("  sing-box {line}");
                    }
                }
            }
        }
        if ok {
            success = true;
            if keep {
                println!(
                    "PID sing-box: {:?}. Нажмите Enter для отключения.",
                    backend.pid()
                );
                let mut s = String::new();
                let _ = std::io::stdin().read_line(&mut s);
            }
            backend.disconnect()?;
            break;
        }
        backend.disconnect()?;
    }
    let direct = Command::new("curl")
        .args(["-sS", "--max-time", "10", &test_url])
        .output();
    if let Ok(d) = direct {
        println!(
            "direct body={:?}",
            String::from_utf8_lossy(&d.stdout).trim()
        );
    }
    println!("{}", json!({"ok": success}));
    if success {
        Ok(())
    } else {
        Err("ни один из проверенных серверов не пропустил трафик".into())
    }
}
