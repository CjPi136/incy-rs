use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn hash_id(s: &str, len: usize) -> String {
    let digest = Sha256::digest(s.as_bytes());
    let mut out = String::with_capacity(len);
    for b in digest {
        out.push_str(&format!("{:02x}", b));
        if out.len() >= len {
            out.truncate(len);
            break;
        }
    }
    out
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Vless,
    Vmess,
    Trojan,
    Shadowsocks,
    Hysteria2,
    Socks,
    Http,
    Wireguard,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Vless => "VLESS",
            Protocol::Vmess => "VMess",
            Protocol::Trojan => "Trojan",
            Protocol::Shadowsocks => "SS",
            Protocol::Hysteria2 => "Hysteria2",
            Protocol::Socks => "SOCKS",
            Protocol::Http => "HTTP",
            Protocol::Wireguard => "WireGuard",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub raw: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub source_name: String,
    #[serde(default)]
    pub ping_ms: Option<u32>,
}

impl Server {
    pub fn detail(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SubInfo {
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub expires: Option<i64>,
    #[serde(default)]
    pub update_hours: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub servers: Vec<Server>,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub info: Option<SubInfo>,
    #[serde(default)]
    pub announce: Option<String>,
    #[serde(default)]
    pub routing_links: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default = "default_true")]
    pub auto_clipboard: bool,
    #[serde(default = "default_true")]
    pub auto_connect: bool,
    #[serde(default = "default_true")]
    pub bypass_ru: bool,
    #[serde(default = "default_true")]
    pub system_proxy: bool,
    #[serde(default)]
    pub tun_mode: bool,
    #[serde(default = "default_port")]
    pub http_port: u16,
    #[serde(default = "default_update_hours")]
    pub update_hours: u64,
}

fn default_true() -> bool {
    true
}
fn default_port() -> u16 {
    2080
}
fn default_update_hours() -> u64 {
    12
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_clipboard: true,
            auto_connect: true,
            bypass_ru: true,
            system_proxy: true,
            tun_mode: false,
            http_port: default_port(),
            update_hours: default_update_hours(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AppData {
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub manual_servers: Vec<Server>,
    #[serde(default)]
    pub selected_server: Option<String>,
    #[serde(default)]
    pub settings: Settings,
}

impl AppData {
    pub fn all_servers(&self) -> Vec<Server> {
        let mut out = Vec::new();
        for s in &self.subscriptions {
            out.extend(s.servers.iter().cloned());
        }
        out.extend(self.manual_servers.iter().cloned());
        out.sort_by(|a, b| {
            let ga = if a.source.is_empty() { "0" } else { "1" };
            let gb = if b.source.is_empty() { "0" } else { "1" };
            ga.cmp(gb)
                .then_with(|| a.source_name.cmp(&b.source_name))
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    pub fn find_server(&self, id: &str) -> Option<Server> {
        self.all_servers().into_iter().find(|s| s.id == id)
    }

    pub fn remove_server(&mut self, id: &str) -> bool {
        let before = self.manual_servers.len();
        self.manual_servers.retain(|s| s.id != id);
        if self.manual_servers.len() != before {
            if self.selected_server.as_deref() == Some(id) {
                self.selected_server = None;
            }
            return true;
        }
        false
    }
}
