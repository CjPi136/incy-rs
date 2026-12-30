use crate::link::{detect_input, parse_share_link, Detected};
use crate::model::{now_unix, AppData, Protocol, Server, Settings, Subscription};
use crate::proxy::{self, SavedProxy};
use crate::singbox;
use crate::sub::{self, new_subscription, parse_raw_body};
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub state_file: PathBuf,
    pub config_file: PathBuf,
    pub log_file: PathBuf,
    pub bin_dir: PathBuf,
    pub proxy_backup: PathBuf,
}

impl Paths {
    pub fn discover() -> Self {
        let (config_dir, data_dir) = if let Some(root) = std::env::var_os("INCY_RS_HOME") {
            let root = PathBuf::from(root);
            (
                root.join(".config/incy-rs"),
                root.join(".local/share/incy-rs"),
            )
        } else {
            (
                dirs::config_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("incy-rs"),
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("incy-rs"),
            )
        };
        let runtime_dir = config_dir.join("runtime");
        let bin_dir = data_dir.join("bin");
        Self {
            state_file: config_dir.join("state.json"),
            config_file: runtime_dir.join("sing-box.json"),
            log_file: runtime_dir.join("sing-box.log"),
            proxy_backup: config_dir.join("proxy_backup.json"),
            config_dir,
            data_dir,
            runtime_dir,
            bin_dir,
        }
    }

    pub fn ensure(&self) -> Result<(), String> {
        fs::create_dir_all(&self.config_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.runtime_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.bin_dir).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct SubscriptionView {
    pub id: String,
    pub name: String,
    pub url: String,
    pub count: usize,
    pub updated_at: i64,
    pub used: u64,
    pub total: u64,
    pub expires: Option<i64>,
    pub announce: Option<String>,
    pub update_hours: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub connected: bool,
    pub busy: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub selected_id: Option<String>,
    pub servers: Vec<Server>,
    pub subscriptions: Vec<SubscriptionView>,
    pub settings: Settings,
    pub core_path: Option<String>,
    pub core_version: Option<String>,
    pub connected_at: Option<i64>,
    pub proxy_addr: String,
    pub tun_active: bool,
    pub routing_links: usize,
}

#[derive(Clone, Debug)]
pub enum ImportOutcome {
    Subscription {
        name: String,
        count: usize,
        skipped: usize,
    },
    Server {
        name: String,
        count: usize,
    },
    Action(String),
}

impl ImportOutcome {
    pub fn describe(&self) -> String {
        match self {
            ImportOutcome::Subscription {
                name,
                count,
                skipped,
            } => {
                if *skipped > 0 {
                    format!("Подписка «{name}»: {count} серверов (пропущено {skipped})")
                } else {
                    format!("Подписка «{name}»: {count} серверов")
                }
            }
            ImportOutcome::Server { name, count } => {
                if *count > 1 {
                    format!("Добавлено серверов: {count} ({name})")
                } else {
                    format!("Сервер «{name}» добавлен")
                }
            }
            ImportOutcome::Action(a) => a.clone(),
        }
    }
}

fn core_bin_name() -> &'static str {
    if cfg!(windows) {
        "sing-box.exe"
    } else {
        "sing-box"
    }
}

pub fn find_singbox(paths: &Paths) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("INCY_RS_SINGBOX") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let name = core_bin_name();
    let mut candidates = vec![paths.bin_dir.join(name)];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            candidates.push(dir.join("bin").join(name));
            candidates.push(dir.join("../bin").join(name));
            candidates.push(dir.join("../../bin").join(name));
            candidates.push(dir.join("../../../bin").join(name));
        }
    }
    candidates.push(PathBuf::from("bin").join(name));
    if let Some(paths_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths_env) {
            candidates.push(dir.join(name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn ping_host(host: &str, port: u16) -> Option<u32> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs().ok()?.take(4).collect();
    for addr in addrs {
        let start = Instant::now();
        if TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).is_ok() {
            return Some(start.elapsed().as_millis().min(9999) as u32);
        }
    }
    None
}

pub fn ping_server(server: &Server) -> Option<u32> {
    ping_host(&server.host, server.port)
}

struct CoreManager {
    child: Option<Child>,
    tun: bool,
}

impl CoreManager {
    fn new() -> Self {
        Self {
            child: None,
            tun: false,
        }
    }

    fn is_running(&mut self) -> bool {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    false
                }
                Ok(None) => true,
                Err(_) => false,
            }
        } else {
            false
        }
    }

    fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }

    fn start(
        &mut self,
        bin: &Path,
        config: &Path,
        log: &Path,
        port: u16,
        tun: bool,
    ) -> Result<(), String> {
        if self.is_running() {
            return Ok(());
        }
        if let Some(parent) = log.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let log_file = fs::File::create(log).map_err(|e| format!("лог: {e}"))?;
        let log_err = log_file.try_clone().map_err(|e| e.to_string())?;
        let log_out = log_file.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(bin);
        cmd.arg("run")
            .arg("-c")
            .arg(config)
            .env("GOMEMLIMIT", "64MiB")
            .env("GOGC", "50")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err));
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("запуск {}: {e}", bin.display()))?;

        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let deadline = Instant::now() + Duration::from_millis(4500);
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let log_text = tail_file(log, 500);
                return Err(format!("sing-box завершился ({status}). {log_text}"));
            }
            if TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok() {
                std::thread::sleep(Duration::from_millis(120));
                if let Ok(Some(status)) = child.try_wait() {
                    let log_text = tail_file(log, 500);
                    return Err(format!("sing-box завершился ({status}). {log_text}"));
                }
                self.child = Some(child);
                self.tun = tun;
                return Ok(());
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let log_text = tail_file(log, 500);
                return Err(format!(
                    "sing-box не открыл порт {port} за 4.5с. {log_text}"
                ));
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.tun = false;
    }
}

fn tail_file(path: &Path, max_chars: usize) -> String {
    let Ok(mut f) = fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub((max_chars * 2) as u64);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let s = String::from_utf8_lossy(&buf).replace('\n', " ");
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max_chars {
        chars[chars.len() - max_chars..].iter().collect()
    } else {
        s
    }
}

#[cfg(target_os = "linux")]
fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| p.is_file())
    })
}

#[cfg(target_os = "linux")]
fn has_tun_caps(bin: &Path) -> bool {
    let Some(getcap) = find_in_path("getcap") else {
        return false;
    };
    Command::new(getcap)
        .arg(bin)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("cap_net_admin"))
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn ensure_tun_caps(bin: &Path) -> Result<(), String> {
    if has_tun_caps(bin) || unsafe { libc::geteuid() } == 0 {
        return Ok(());
    }
    let setcap = find_in_path("setcap").unwrap_or_else(|| PathBuf::from("setcap"));
    let status = Command::new("pkexec")
        .arg(&setcap)
        .args(["cap_net_admin+ep"])
        .arg(bin)
        .status()
        .map_err(|e| format!("pkexec недоступен: {e}"))?;
    if !status.success() {
        return Err(
            "Не удалось выдать sing-box право cap_net_admin (нужен пароль администратора)".into(),
        );
    }
    if has_tun_caps(bin) {
        Ok(())
    } else {
        Err("cap_net_admin не установился (возможно, файловая система не поддерживает capabilities)".into())
    }
}

#[cfg(windows)]
fn is_elevated_windows() -> bool {
    use std::os::windows::process::CommandExt;
    Command::new("net")
        .arg("session")
        .creation_flags(0x08000000)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn ensure_tun_caps(bin: &Path) -> Result<(), String> {
    let has_wintun = bin
        .parent()
        .map(|d| d.join("wintun.dll").is_file())
        .unwrap_or(false);
    if !has_wintun {
        return Err(
            "TUN-режим на Windows: нужен wintun.dll рядом с sing-box.exe (wintun.net)".into(),
        );
    }
    if is_elevated_windows() {
        Ok(())
    } else {
        Err("TUN-режим на Windows требует запуск INCY от имени администратора".into())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn ensure_tun_caps(_bin: &Path) -> Result<(), String> {
    Err("TUN-режим на этой ОС пока не реализован".into())
}

fn download_singbox(paths: &Paths) -> Result<PathBuf, String> {
    let agent = sub::agent();
    let meta = agent
        .get("https://api.github.com/repos/SagerNet/sing-box/releases/latest")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("GitHub API: {e}"))?;
    let v: Value = meta.into_json().map_err(|e| e.to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .ok_or("не найден tag sing-box")?
        .to_string();
    let ver = tag.trim_start_matches('v');
    let (os_part, arch_part) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("linux", "amd64"),
        ("linux", "aarch64") => ("linux", "arm64"),
        ("macos", "aarch64") => ("darwin", "arm64"),
        ("macos", "x86_64") => ("darwin", "amd64"),
        ("windows", "x86_64") => ("windows", "amd64"),
        ("windows", "aarch64") => ("windows", "arm64"),
        (os, arch) => {
            return Err(format!(
                "автозагрузка sing-box для {os}/{arch} не поддерживается"
            ))
        }
    };
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    let want = format!("sing-box-{ver}-{os_part}-{arch_part}.{ext}");
    let assets = v
        .get("assets")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let asset = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(want.as_str()))
        .or_else(|| {
            assets.iter().find(|a| {
                let n = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
                n.contains(&format!("{os_part}-{arch_part}"))
                    && n.ends_with(&format!(".{ext}"))
                    && !n.contains("musl")
                    && !n.contains("glibc")
            })
        })
        .ok_or_else(|| format!("не найден архив {want} в релизе {tag}"))?;
    let url = asset
        .get("browser_download_url")
        .and_then(|x| x.as_str())
        .ok_or("нет ссылки на ассет")?;
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("скачивание sing-box: {e}"))?;
    let mut data = Vec::new();
    resp.into_reader()
        .take(120 * 1024 * 1024)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    let wanted_bin = core_bin_name();
    let mut extras: Vec<(String, Vec<u8>)> = Vec::new();
    let binary = if ext == "zip" {
        let reader = std::io::Cursor::new(&data[..]);
        let mut archive = zip::ZipArchive::new(reader).map_err(|e| format!("zip: {e}"))?;
        let mut found: Option<Vec<u8>> = None;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().rsplit('/').next().unwrap_or("").to_string();
            if name == "sing-box.exe" || name == "sing-box" {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                found = Some(buf);
            } else if name.to_ascii_lowercase().ends_with(".dll") {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                extras.push((name, buf));
            }
        }
        found.ok_or("в zip-архиве sing-box не найден бинарник")?
    } else {
        let gz = flate2::read::GzDecoder::new(&data[..]);
        let mut archive = tar::Archive::new(gz);
        let mut found: Option<Vec<u8>> = None;
        let entries = archive.entries().map_err(|e| e.to_string())?;
        for entry in entries.flatten() {
            let path = entry.path().map(|p| p.to_path_buf()).unwrap_or_default();
            if path.file_name().and_then(|n| n.to_str()) == Some(wanted_bin) {
                let mut buf = Vec::new();
                let mut entry = entry;
                if entry.read_to_end(&mut buf).is_ok() {
                    found = Some(buf);
                    break;
                }
            }
        }
        found.ok_or("в архиве sing-box не найден бинарник")?
    };
    fs::create_dir_all(&paths.bin_dir).map_err(|e| e.to_string())?;
    let dest = paths.bin_dir.join(wanted_bin);
    let tmp = paths.bin_dir.join(format!("{wanted_bin}.tmp"));
    fs::write(&tmp, binary).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    for (name, bytes) in extras {
        let dll_dest = paths.bin_dir.join(&name);
        let dll_tmp = paths.bin_dir.join(format!("{name}.tmp"));
        fs::write(&dll_tmp, bytes).map_err(|e| e.to_string())?;
        fs::rename(&dll_tmp, &dll_dest).map_err(|e| e.to_string())?;
    }
    Ok(dest)
}

pub struct Backend {
    pub paths: Paths,
    pub data: AppData,
    core: CoreManager,
    saved_proxy: Option<SavedProxy>,
    pub busy: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
    core_path: Option<PathBuf>,
    core_version: Option<String>,
    connected_at: Option<i64>,
}

impl Backend {
    pub fn new() -> Self {
        let paths = Paths::discover();
        let _ = paths.ensure();
        let mut data: AppData = fs::read(&paths.state_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        for s in data
            .subscriptions
            .iter_mut()
            .flat_map(|s| s.servers.iter_mut())
            .chain(data.manual_servers.iter_mut())
        {
            s.ping_ms = None;
        }
        let core_path = find_singbox(&paths);
        let core_version = core_path.as_deref().and_then(core_version_of);
        let mut backend = Self {
            paths,
            data,
            core: CoreManager::new(),
            saved_proxy: None,
            busy: None,
            notice: None,
            error: None,
            core_path,
            core_version,
            connected_at: None,
        };
        backend.restore_stale_proxy();
        backend.ensure_selection();
        backend
    }

    fn restore_stale_proxy(&mut self) {
        if let Ok(bytes) = fs::read(&self.paths.proxy_backup) {
            if let Ok(saved) = serde_json::from_slice::<SavedProxy>(&bytes) {
                let _ = proxy::restore(&saved);
            }
            let _ = fs::remove_file(&self.paths.proxy_backup);
        }
    }

    fn ensure_selection(&mut self) {
        let servers = self.data.all_servers();
        if servers.is_empty() {
            self.data.selected_server = None;
            return;
        }
        let valid = self
            .data
            .selected_server
            .as_deref()
            .map(|id| servers.iter().any(|s| s.id == id))
            .unwrap_or(false);
        if !valid {
            self.data.selected_server = servers.first().map(|s| s.id.clone());
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let _ = self.paths.ensure();
        let bytes = serde_json::to_vec_pretty(&self.data).map_err(|e| e.to_string())?;
        let tmp = self.paths.state_file.with_extension("json.tmp");
        fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.paths.state_file).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn ensure_core(&mut self) -> Result<PathBuf, String> {
        if let Some(p) = find_singbox(&self.paths) {
            if self.core_path.as_deref() != Some(p.as_path()) {
                self.core_version = core_version_of(&p);
                self.core_path = Some(p.clone());
            }
            return Ok(p);
        }
        self.notice = Some("Скачиваю ядро sing-box…".into());
        let dest = download_singbox(&self.paths)?;
        self.core_version = core_version_of(&dest);
        self.core_path = Some(dest.clone());
        Ok(dest)
    }

    pub fn is_connected(&mut self) -> bool {
        self.core.is_running()
    }

    pub fn connected_since(&self) -> Option<i64> {
        self.connected_at
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let connected = self.core.is_running();
        let servers = self.data.all_servers();
        let subscriptions = self
            .data
            .subscriptions
            .iter()
            .map(|s| SubscriptionView {
                id: s.id.clone(),
                name: s.name.clone(),
                url: s.url.clone(),
                count: s.servers.len(),
                updated_at: s.updated_at,
                used: s.info.as_ref().map(|i| i.used).unwrap_or(0),
                total: s.info.as_ref().map(|i| i.total).unwrap_or(0),
                expires: s.info.as_ref().and_then(|i| i.expires),
                announce: s.announce.clone(),
                update_hours: s.info.as_ref().and_then(|i| i.update_hours),
            })
            .collect();
        let routing_links = self
            .data
            .subscriptions
            .iter()
            .map(|s| s.routing_links.len())
            .sum();
        let proxy_addr = format!("127.0.0.1:{}", self.data.settings.http_port);
        Snapshot {
            connected,
            busy: self.busy.clone(),
            error: self.error.clone(),
            notice: self.notice.clone(),
            selected_id: self.data.selected_server.clone(),
            servers,
            subscriptions,
            settings: self.data.settings.clone(),
            core_path: self.core_path.as_ref().map(|p| p.display().to_string()),
            core_version: self.core_version.clone(),
            connected_at: self.connected_at,
            proxy_addr,
            tun_active: connected && self.core.tun,
            routing_links,
        }
    }

    pub fn clear_messages(&mut self) {
        self.error = None;
        self.notice = None;
    }

    pub fn select_server(&mut self, id: &str) -> Result<(), String> {
        if !self.data.all_servers().iter().any(|s| s.id == id) {
            return Err("сервер не найден".into());
        }
        self.data.selected_server = Some(id.to_string());
        self.save()?;
        if self.is_connected() {
            self.stop_core();
            self.start_core()?;
        }
        Ok(())
    }

    pub fn set_ping(&mut self, id: &str, ms: Option<u32>) {
        for s in self
            .data
            .subscriptions
            .iter_mut()
            .flat_map(|s| s.servers.iter_mut())
            .chain(self.data.manual_servers.iter_mut())
        {
            if s.id == id {
                s.ping_ms = ms;
            }
        }
    }

    pub fn import_text(&mut self, input: &str) -> Result<ImportOutcome, String> {
        let text = input.trim();
        if text.is_empty() {
            return Err("Пустая ссылка".into());
        }
        let detected = detect_input(text)?;
        match detected {
            Detected::Server(raw) => {
                let server = parse_share_link(&raw, "manual", "Вручную")?;
                let name = server.name.clone();
                if let Some(existing) = self
                    .data
                    .manual_servers
                    .iter()
                    .find(|s| s.raw == server.raw)
                {
                    let id = existing.id.clone();
                    self.data.selected_server = Some(id);
                    self.save()?;
                    return Ok(ImportOutcome::Server { name, count: 1 });
                }
                self.data.manual_servers.push(server);
                let id = self.data.manual_servers.last().map(|s| s.id.clone());
                if self.data.selected_server.is_none() {
                    self.data.selected_server = id;
                }
                self.save()?;
                if self.data.settings.auto_connect && !self.is_connected() {
                    if let Err(e) = self.start_core_and_proxy() {
                        self.error = Some(e);
                    }
                }
                Ok(ImportOutcome::Server { name, count: 1 })
            }
            Detected::SubscriptionUrl(url) => self.add_subscription_url(&url, None),
            Detected::Crypt1 { url, name } => {
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.add_subscription_url(&url, name)
                } else {
                    self.import_text(&url)
                }
            }
            Detected::RawBody(body) => {
                let servers = parse_raw_body(&body, "Вручную")?;
                let mut count = 0usize;
                let mut first_name = String::new();
                let mut first_id: Option<String> = None;
                for mut s in servers {
                    let found = self
                        .data
                        .manual_servers
                        .iter()
                        .find(|x| x.raw == s.raw)
                        .map(|x| x.id.clone());
                    if let Some(id) = found {
                        first_id.get_or_insert(id);
                        continue;
                    }
                    s.source = "manual".into();
                    s.source_name = "Вручную".into();
                    if first_name.is_empty() {
                        first_name = s.name.clone();
                    }
                    if first_id.is_none() {
                        first_id = Some(s.id.clone());
                    }
                    self.data.manual_servers.push(s);
                    count += 1;
                }
                if count > 0 {
                    if self.data.selected_server.is_none() {
                        self.data.selected_server = first_id;
                    }
                    self.save()?;
                }
                Ok(ImportOutcome::Server {
                    name: if first_name.is_empty() {
                        "Вручную".into()
                    } else {
                        first_name
                    },
                    count: count.max(1),
                })
            }
            Detected::Action(action) => {
                let text = match action.as_str() {
                    "connect" => {
                        self.connect()?;
                        "Подключено".to_string()
                    }
                    "disconnect" => {
                        self.disconnect()?;
                        "Отключено".to_string()
                    }
                    "toggle" => {
                        self.toggle_connect()?;
                        if self.is_connected() {
                            "Подключено".into()
                        } else {
                            "Отключено".into()
                        }
                    }
                    _ => format!(
                        "Подключено: {}",
                        if self.is_connected() {
                            "да"
                        } else {
                            "нет"
                        }
                    ),
                };
                Ok(ImportOutcome::Action(text))
            }
        }
    }

    fn add_subscription_url(
        &mut self,
        url: &str,
        name_hint: Option<String>,
    ) -> Result<ImportOutcome, String> {
        let mut fetched = sub::fetch_subscription(url)?;
        let skipped = fetched.errors.len();
        if fetched.name.is_none() {
            fetched.name = name_hint.filter(|s| !s.trim().is_empty());
        }
        let fetched_name = fetched.name.clone();
        let fetched_servers_count = fetched.servers.len();
        let default_name = fetched_name
            .clone()
            .unwrap_or_else(|| sub::detect_subscription_name(url));
        let sub = new_subscription(default_name, url.to_string(), fetched);
        let sub_id = sub.id.clone();
        let name = sub.name.clone();
        if let Some(existing) = self.data.subscriptions.iter_mut().find(|s| s.url == url) {
            let updated_at = sub.updated_at;
            existing.name = sub.name;
            existing.servers = sub.servers;
            existing.updated_at = updated_at;
            existing.info = sub.info;
            existing.announce = sub.announce;
            existing.routing_links = sub.routing_links;
        } else {
            self.data.subscriptions.push(sub);
        }
        let selected_valid = self
            .data
            .selected_server
            .as_deref()
            .map(|id| self.data.all_servers().iter().any(|s| s.id == id))
            .unwrap_or(false);
        if !selected_valid {
            let first = self
                .data
                .subscriptions
                .iter()
                .find(|s| s.id == sub_id)
                .and_then(|s| s.servers.first())
                .map(|s| s.id.clone());
            self.data.selected_server = first;
        }
        self.save()?;
        if self.data.settings.auto_connect && !self.is_connected() {
            if let Err(e) = self.start_core_and_proxy() {
                self.error = Some(e);
            }
        }
        Ok(ImportOutcome::Subscription {
            name,
            count: fetched_servers_count,
            skipped,
        })
    }

    pub fn refresh_subscription(&mut self, id: &str) -> Result<String, String> {
        let Some(sub) = self.data.subscriptions.iter().find(|s| s.id == id) else {
            return Err("подписка не найдена".into());
        };
        let url = sub.url.clone();
        let old_name = sub.name.clone();
        let mut fetched = sub::fetch_subscription(&url)?;
        if fetched.name.is_none() {
            fetched.name = Some(old_name);
        }
        let skipped = fetched.errors.len();
        let count = fetched.servers.len();
        let fresh = new_subscription(sub::detect_subscription_name(&url), url.clone(), fetched);
        if let Some(existing) = self.data.subscriptions.iter_mut().find(|s| s.id == id) {
            existing.name = fresh.name.clone();
            existing.servers = fresh.servers;
            existing.updated_at = fresh.updated_at;
            existing.info = fresh.info;
            existing.announce = fresh.announce;
            existing.routing_links = fresh.routing_links;
        }
        self.ensure_selection();
        self.save()?;
        if self.is_connected() {
            // если выбранный сервер остался — перезапускать не нужно
            let _ = skipped;
        }
        Ok(format!("Обновлено: {} серверов", count))
    }

    pub fn refresh_all(&mut self) -> Result<String, String> {
        let ids: Vec<String> = self
            .data
            .subscriptions
            .iter()
            .map(|s| s.id.clone())
            .collect();
        if ids.is_empty() {
            return Ok("Подписок нет".into());
        }
        let mut ok = 0;
        let mut errors = Vec::new();
        for id in ids {
            match self.refresh_subscription(&id) {
                Ok(_) => ok += 1,
                Err(e) => errors.push(e),
            }
        }
        if errors.is_empty() {
            Ok(format!("Обновлено подписок: {ok}"))
        } else if ok == 0 {
            Err(errors.join("; "))
        } else {
            Ok(format!("Обновлено: {ok}, ошибок: {}", errors.len()))
        }
    }

    pub fn maybe_auto_refresh(&mut self) -> Option<String> {
        let hours = self.data.settings.update_hours;
        let now = now_unix();
        let due = self.data.subscriptions.iter().any(|s| {
            let interval = s
                .info
                .as_ref()
                .and_then(|i| i.update_hours)
                .unwrap_or(hours)
                .max(1) as i64
                * 3600;
            s.updated_at == 0 || now - s.updated_at >= interval
        });
        if due {
            Some("Обновляю подписки…".into())
        } else {
            None
        }
    }

    pub fn remove_subscription(&mut self, id: &str) -> Result<(), String> {
        let selected_inside = self
            .data
            .subscriptions
            .iter()
            .find(|s| s.id == id)
            .map(|s| {
                let sel = self.data.selected_server.as_deref();
                sel.map(|x| s.servers.iter().any(|v| v.id == x))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if selected_inside && self.is_connected() {
            self.disconnect()?;
        }
        self.data.subscriptions.retain(|s| s.id != id);
        self.ensure_selection();
        self.save()?;
        Ok(())
    }

    pub fn remove_server(&mut self, id: &str) -> Result<(), String> {
        if self.data.selected_server.as_deref() == Some(id) && self.is_connected() {
            self.disconnect()?;
        }
        if self.data.remove_server(id) {
            self.ensure_selection();
            self.save()?;
        }
        Ok(())
    }

    fn selected_server(&self) -> Option<Server> {
        if let Some(id) = self.data.selected_server.as_deref() {
            if let Some(s) = self.data.find_server(id) {
                return Some(s);
            }
        }
        self.data.all_servers().into_iter().next()
    }

    fn stop_core(&mut self) {
        self.core.stop();
        self.connected_at = None;
    }

    fn start_core(&mut self) -> Result<(), String> {
        if self.core.is_running() {
            return Ok(());
        }
        let server = self
            .selected_server()
            .ok_or("Нет доступного сервера — добавьте подписку или ссылку")?;
        let _ = self.paths.ensure();
        let bin = self.ensure_core()?;
        let tun = self.data.settings.tun_mode;
        if tun {
            ensure_tun_caps(&bin)?;
        }
        let config = singbox::build_config(&server, &self.data.settings, tun)?;
        let pretty = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
        fs::write(&self.paths.config_file, pretty).map_err(|e| e.to_string())?;
        self.core.start(
            &bin,
            &self.paths.config_file,
            &self.paths.log_file,
            self.data.settings.http_port,
            tun,
        )?;
        self.connected_at = Some(now_unix());
        Ok(())
    }

    fn enable_proxy(&mut self) -> Result<(), String> {
        let port = self.data.settings.http_port;
        match proxy::enable(port) {
            Ok(saved) => {
                if let Ok(bytes) = serde_json::to_vec(&saved) {
                    let _ = fs::write(&self.paths.proxy_backup, bytes);
                }
                self.saved_proxy = Some(saved);
                Ok(())
            }
            Err(e) => {
                self.notice = Some(format!(
                    "Прокси запущен на 127.0.0.1:{port}, но системный прокси не настроен: {e}"
                ));
                Ok(())
            }
        }
    }

    fn restore_proxy(&mut self) {
        let saved = self.saved_proxy.take().or_else(|| {
            fs::read(&self.paths.proxy_backup)
                .ok()
                .and_then(|b| serde_json::from_slice::<SavedProxy>(&b).ok())
        });
        if let Some(saved) = saved {
            let _ = proxy::restore(&saved);
        }
        let _ = fs::remove_file(&self.paths.proxy_backup);
    }

    fn start_core_and_proxy(&mut self) -> Result<(), String> {
        self.error = None;
        self.notice = None;
        self.start_core()?;
        if self.data.settings.system_proxy {
            self.enable_proxy()?;
        }
        if self.notice.is_none() {
            let mode = if self.core.tun {
                "TUN + прокси"
            } else {
                "прокси"
            };
            self.notice = Some(format!("Подключено ({mode})"));
        }
        Ok(())
    }

    pub fn connect(&mut self) -> Result<(), String> {
        if self.is_connected() {
            return Ok(());
        }
        self.start_core_and_proxy()
    }

    pub fn disconnect(&mut self) -> Result<(), String> {
        self.stop_core();
        self.restore_proxy();
        self.error = None;
        self.notice = Some("Отключено".into());
        Ok(())
    }

    pub fn toggle_connect(&mut self) -> Result<(), String> {
        if self.is_connected() {
            self.disconnect()
        } else {
            self.connect()
        }
    }

    fn apply_proxy_settings(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if self.saved_proxy.is_some() {
                return Ok(());
            }
            let port = self.data.settings.http_port;
            let saved = proxy::enable(port)?;
            if let Ok(bytes) = serde_json::to_vec(&saved) {
                let _ = fs::write(&self.paths.proxy_backup, bytes);
            }
            self.saved_proxy = Some(saved);
            Ok(())
        } else {
            self.restore_proxy();
            Ok(())
        }
    }

    pub fn apply_settings(&mut self, new_settings: Settings) -> Result<(), String> {
        let old = self.data.settings.clone();
        let connected = self.is_connected();
        let config_changed = old.bypass_ru != new_settings.bypass_ru
            || old.http_port != new_settings.http_port
            || old.tun_mode != new_settings.tun_mode;
        let proxy_changed = old.system_proxy != new_settings.system_proxy;
        self.data.settings = new_settings.clone();
        self.save()?;

        if !connected {
            if new_settings.system_proxy != old.system_proxy && !new_settings.system_proxy {
                self.restore_proxy();
            }
            self.error = None;
            return Ok(());
        }

        if config_changed {
            self.stop_core();
            if let Err(e) = self.start_core() {
                self.data.settings = old;
                let _ = self.save();
                self.restore_proxy();
                self.error = Some(e.clone());
                return Err(e);
            }
            self.connected_at = Some(now_unix());
        }
        if proxy_changed {
            if let Err(e) = self.apply_proxy_settings(new_settings.system_proxy) {
                self.data.settings.system_proxy = false;
                let _ = self.save();
                self.error = Some(format!("Системный прокси: {e}"));
                return Err(format!("Системный прокси: {e}"));
            }
        }
        self.error = None;
        self.notice = Some(if config_changed {
            "Настройки применены, переподключено".into()
        } else {
            "Настройки сохранены".into()
        });
        Ok(())
    }

    pub fn core_info(&self) -> (Option<String>, Option<String>) {
        (
            self.core_path.as_ref().map(|p| p.display().to_string()),
            self.core_version.clone(),
        )
    }

    pub fn pid(&self) -> Option<u32> {
        self.core.pid()
    }
}

fn core_version_of(bin: &Path) -> Option<String> {
    Command::new(bin)
        .arg("version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
}

pub fn protocol_label(p: Protocol) -> &'static str {
    p.label()
}

#[allow(dead_code)]
fn _keep_types(_: Subscription, _: std::time::SystemTime) {}
