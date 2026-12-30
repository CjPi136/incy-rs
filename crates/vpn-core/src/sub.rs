use crate::crypt1::decode_b64_auto;
use crate::link::{detect_input, is_share_link, parse_share_link, Detected};
use crate::model::{hash_id, now_unix, Protocol, Server, SubInfo, Subscription};
use serde_json::Value;
use ureq::Agent;
use urlencoding::encode;

pub struct FetchedSubscription {
    pub name: Option<String>,
    pub servers: Vec<Server>,
    pub info: Option<SubInfo>,
    pub announce: Option<String>,
    pub routing_links: Vec<String>,
    pub errors: Vec<String>,
}

struct RawBody {
    name: Option<String>,
    announce: Option<String>,
    links: Vec<String>,
    routing_links: Vec<String>,
    info: Option<SubInfo>,
}

fn b64_text(s: &str) -> Option<String> {
    decode_b64_auto(s)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
}

fn meta_value(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("base64:") {
        b64_text(rest.trim()).unwrap_or_else(|| rest.to_string())
    } else {
        s.trim().to_string()
    }
}

fn parse_userinfo(v: &str) -> SubInfo {
    let mut info = SubInfo::default();
    for part in v.split(';') {
        let Some((k, val)) = part.split_once('=') else {
            continue;
        };
        let val = val.trim().parse::<i64>().unwrap_or(0);
        match k.trim().to_lowercase().as_str() {
            "upload" => info.used += val.max(0) as u64,
            "download" => info.used += val.max(0) as u64,
            "total" => info.total = val.max(0) as u64,
            "expire" => {
                if val > 0 {
                    info.expires = Some(val);
                }
            }
            _ => {}
        }
    }
    info
}

fn parse_lines(text: &str, out: &mut RawBody) {
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let rest = rest.trim();
            let lower = rest.to_lowercase();
            if let Some(v) = lower.strip_prefix("profile-title:") {
                let orig = &rest[rest.len() - v.len()..];
                let v = meta_value(orig);
                if !v.is_empty() && out.name.is_none() {
                    out.name = Some(v);
                }
            } else if let Some(v) = lower.strip_prefix("announce:") {
                let orig = &rest[rest.len() - v.len()..];
                let v = meta_value(orig);
                if !v.is_empty() && out.announce.is_none() {
                    out.announce = Some(v);
                }
            } else if let Some(v) = lower.strip_prefix("profile-update-interval:") {
                let orig = &rest[rest.len() - v.len()..];
                if let Ok(h) = orig.trim().parse::<u64>() {
                    out.info.get_or_insert_with(SubInfo::default).update_hours = Some(h);
                }
            }
            continue;
        }
        let low = line.to_lowercase();
        if low.contains("://routing/") || low.contains("://autorouting/") {
            out.routing_links.push(line.to_string());
            continue;
        }
        if is_share_link(line) {
            out.links.push(line.to_string());
            continue;
        }
        if let Some(pos) = line.find("://") {
            let scheme = &low[..pos];
            if scheme != "http" && scheme != "https" {
                let candidate = &line[pos - scheme.len()..];
                if is_share_link(candidate) {
                    out.links.push(candidate.trim().to_string());
                }
            }
        }
    }
}

fn parse_body(body: &str) -> RawBody {
    let mut out = RawBody {
        name: None,
        announce: None,
        links: Vec::new(),
        routing_links: Vec::new(),
        info: None,
    };
    let trimmed = body.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return out;
    }
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        return out;
    }
    parse_lines(trimmed, &mut out);
    if out.links.is_empty() && out.routing_links.is_empty() {
        let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() > 16 {
            if let Some(decoded) = b64_text(&compact) {
                parse_lines(&decoded, &mut out);
                if out.links.is_empty() {
                    let d = decoded.trim();
                    if is_share_link(d) {
                        out.links.push(d.to_string());
                    } else if d.starts_with('[') || d.starts_with('{') {
                        return out;
                    }
                }
            }
        }
    }
    out
}

pub fn agent() -> Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(12))
        .timeout_read(std::time::Duration::from_secs(25))
        .timeout_write(std::time::Duration::from_secs(25))
        .redirects(6)
        .user_agent("INCY/1.0 (incy-rs)")
        .build()
}

fn jstr(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn jget<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| !x.is_null())
}

fn jfield(v: &Value, key: &str) -> Option<String> {
    jget(v, key).and_then(jstr)
}

fn jbool(v: &Value, key: &str) -> bool {
    match jget(v, key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.to_lowercase().as_str(), "1" | "true" | "yes"),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

fn jhost(v: &Value, key: &str) -> Option<String> {
    match jget(v, key) {
        Some(Value::String(s)) => jstr(&Value::String(s.clone())),
        Some(Value::Array(a)) => {
            let list: Vec<String> = a.iter().filter_map(jstr).collect();
            if list.is_empty() {
                None
            } else {
                Some(list.join(","))
            }
        }
        _ => None,
    }
}

fn url_host(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{}]", host)
    } else {
        host.to_string()
    }
}

fn val_opt(seen: &mut Vec<(String, String)>, key: &str, value: Option<String>) {
    if let Some(v) = value {
        if !v.is_empty() {
            seen.push((key.to_string(), v));
        }
    }
}

fn xray_vless_link(o: &Value, name: &str) -> Option<String> {
    let settings = jget(o, "settings")?;
    let vnext = jget(settings, "vnext")
        .and_then(|v| v.as_array())?
        .first()?;
    let host = jfield(vnext, "address")?;
    let port = jfield(vnext, "port")?;
    let user = jget(vnext, "users").and_then(|v| v.as_array())?.first()?;
    let uuid = jfield(user, "id")?;
    let flow = jfield(user, "flow");

    let stream = jget(o, "streamSettings").cloned().unwrap_or(Value::Null);
    let net = jfield(&stream, "network")
        .unwrap_or_else(|| "tcp".into())
        .to_lowercase();
    let security = jfield(&stream, "security")
        .unwrap_or_else(|| "none".into())
        .to_lowercase();
    if matches!(
        net.as_str(),
        "xhttp" | "splithttp" | "kcp" | "quic" | "mekya"
    ) {
        return None;
    }
    if !matches!(
        net.as_str(),
        "tcp" | "raw" | "ws" | "grpc" | "http" | "h2" | "httpupgrade"
    ) {
        return None;
    }
    if !matches!(security.as_str(), "none" | "" | "tls" | "reality") {
        return None;
    }

    let tls_key = if security == "reality" {
        "realitySettings"
    } else {
        "tlsSettings"
    };
    let tls = jget(&stream, tls_key).cloned().unwrap_or(Value::Null);
    let mut params: Vec<(String, String)> = Vec::new();
    val_opt(&mut params, "type", Some(net.clone()));
    if !security.is_empty() && security != "none" {
        params.push(("security".into(), security.clone()));
    }
    if let Some(v) = jfield(&tls, "serverName").or_else(|| jfield(&tls, "server_name")) {
        params.push(("sni".into(), v));
    }
    if let Some(v) = jfield(&tls, "fingerprint") {
        params.push(("fp".into(), v));
    }
    if let Some(v) = jfield(&tls, "publicKey").or_else(|| jfield(&tls, "public_key")) {
        params.push(("pbk".into(), v));
    }
    if let Some(v) = jfield(&tls, "shortId").or_else(|| jfield(&tls, "short_id")) {
        params.push(("sid".into(), v));
    }
    if let Some(v) = jfield(&tls, "spiderX").or_else(|| jfield(&tls, "spider_x")) {
        params.push(("spx".into(), v));
    }
    if let Some(v) = jhost(&tls, "alpn") {
        params.push(("alpn".into(), v));
    }
    if jbool(&tls, "allowInsecure") || jbool(&tls, "insecure") {
        params.push(("insecure".into(), "1".into()));
    }
    if security == "reality" && !params.iter().any(|(k, _)| k == "pbk") {
        return None;
    }

    let net_settings_key = match net.as_str() {
        "ws" => Some("wsSettings"),
        "grpc" => Some("grpcSettings"),
        "http" | "h2" => Some("httpSettings"),
        "httpupgrade" => Some("httpupgradeSettings"),
        _ => None,
    };
    if let Some(key) = net_settings_key {
        let ns = jget(&stream, key).cloned().unwrap_or(Value::Null);
        let path = jfield(&ns, "path");
        val_opt(&mut params, "path", path);
        let host_opt = jfield(&ns, "host")
            .or_else(|| jfield(&ns, "authority"))
            .or_else(|| {
                jget(&ns, "headers")
                    .and_then(|h| jget(h, "Host").or_else(|| jget(h, "host")))
                    .and_then(jstr)
            });
        val_opt(&mut params, "host", host_opt);
        let service = jfield(&ns, "serviceName").or_else(|| jfield(&ns, "service_name"));
        val_opt(&mut params, "serviceName", service);
    }
    val_opt(&mut params, "flow", flow);

    let query: String = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let mut link = format!("vless://{}@{}:{}", encode(&uuid), url_host(&host), port);
    if !query.is_empty() {
        link.push('?');
        link.push_str(&query);
    }
    link.push('#');
    link.push_str(&encode(name));
    Some(link)
}

fn xray_hysteria_link(o: &Value, name: &str) -> Option<String> {
    let settings = jget(o, "settings")?;
    let stream = jget(o, "streamSettings").cloned().unwrap_or(Value::Null);
    let hs = jget(&stream, "hysteriaSettings")
        .cloned()
        .unwrap_or(Value::Null);
    let version = jfield(&hs, "version").or_else(|| jfield(settings, "version"));
    let is_v2 = jfield(o, "protocol")
        .map(|p| p.eq_ignore_ascii_case("hysteria2"))
        .unwrap_or(false)
        || version.as_deref() == Some("2");
    if !is_v2 {
        return None;
    }
    let host = jfield(settings, "address").or_else(|| jfield(settings, "server"))?;
    let port = jfield(settings, "port").or_else(|| jfield(settings, "server_port"))?;
    let auth = jfield(&hs, "auth")
        .or_else(|| jfield(settings, "auth"))
        .or_else(|| jfield(settings, "password"))?;
    let tls = jget(&stream, "tlsSettings").cloned().unwrap_or(Value::Null);
    let mut params: Vec<(String, String)> = Vec::new();
    val_opt(&mut params, "sni", jfield(&tls, "serverName"));
    val_opt(&mut params, "alpn", jhost(&tls, "alpn"));
    if jbool(&tls, "allowInsecure") || jbool(&tls, "insecure") {
        params.push(("insecure".into(), "1".into()));
    }
    let query: String = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let mut link = format!("hysteria2://{}@{}:{}", encode(&auth), url_host(&host), port);
    if !query.is_empty() {
        link.push('?');
        link.push_str(&query);
    }
    link.push('#');
    link.push_str(&encode(name));
    Some(link)
}

fn xray_outbound_link(o: &Value, name: &str) -> Option<String> {
    let protocol = jfield(o, "protocol")?.to_lowercase();
    let tag = jfield(o, "tag").unwrap_or_default().to_lowercase();
    if tag.contains("loopback") {
        return None;
    }
    match protocol.as_str() {
        "vless" => xray_vless_link(o, name),
        "hysteria" | "hysteria2" => xray_hysteria_link(o, name),
        _ => None,
    }
}

fn xray_outbound_link_rank(o: &Value, name: &str) -> Option<(u8, String)> {
    let protocol = jfield(o, "protocol")?.to_lowercase();
    let tag = jfield(o, "tag").unwrap_or_default().to_lowercase();
    if tag.contains("loopback") {
        return None;
    }
    let stream = jget(o, "streamSettings").cloned().unwrap_or(Value::Null);
    let net = jfield(&stream, "network")
        .unwrap_or_else(|| "tcp".into())
        .to_lowercase();
    let sec = jfield(&stream, "security")
        .unwrap_or_else(|| "none".into())
        .to_lowercase();
    let rank = match protocol.as_str() {
        "vless" => {
            if net == "ws" && sec == "tls" {
                0
            } else if matches!(net.as_str(), "http" | "h2" | "httpupgrade") && sec == "tls" {
                1
            } else if net == "tcp" && sec == "tls" {
                2
            } else if net == "grpc" && sec == "reality" {
                3
            } else if net == "tcp" && sec == "reality" {
                4
            } else {
                5
            }
        }
        "hysteria" | "hysteria2" => 1,
        _ => return None,
    };
    Some((rank, xray_outbound_link(o, name)?))
}

fn parse_xray_json(body: &str) -> Vec<String> {
    let trimmed = body.trim().trim_start_matches('\u{feff}');
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let items: Vec<&Value> = match &value {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![&value],
        _ => return Vec::new(),
    };
    let mut links = Vec::new();
    for item in items {
        let Some(outbounds) = jget(item, "outbounds").and_then(|v| v.as_array()) else {
            continue;
        };
        let name = jfield(item, "remarks")
            .or_else(|| jget(item, "meta").and_then(|m| jfield(m, "serverDescription")))
            .unwrap_or_default();
        let name = if name.is_empty() {
            "Xray".to_string()
        } else {
            name
        };
        let mut best: Option<(u8, String)> = None;
        for ob in outbounds {
            let Some((rank, link)) = xray_outbound_link_rank(ob, &name) else {
                continue;
            };
            if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                best = Some((rank, link));
            }
        }
        if let Some((_, link)) = best {
            links.push(link);
        }
    }
    links
}

pub fn fetch_subscription(url: &str) -> Result<FetchedSubscription, String> {
    let resp = agent()
        .get(url)
        .set("Accept", "*/*")
        .call()
        .map_err(|e| format!("ошибка загрузки подписки: {e}"))?;
    let status = resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("сервер подписки вернул HTTP {status}"));
    }
    let header = |name: &str| resp.header(name).map(|s| s.trim().to_string());
    let h_title = header("profile-title");
    let h_announce = header("announce");
    let h_update = header("profile-update-interval");
    let h_userinfo = header("subscription-userinfo");
    let h_routing = header("routing");
    let h_autorouting = header("autorouting");
    let body = resp
        .into_string()
        .map_err(|e| format!("ошибка чтения ответа: {e}"))?;

    let mut parsed = parse_body(&body);
    if parsed.links.is_empty() {
        let json_links = parse_xray_json(&body);
        if !json_links.is_empty() {
            parsed.links.extend(json_links);
        }
    }

    if parsed.name.is_none() {
        if let Some(t) = h_title {
            let t = t
                .strip_prefix("base64:")
                .map(|x| b64_text(x).unwrap_or_else(|| x.to_string()))
                .unwrap_or(t);
            let t = t.trim().to_string();
            if !t.is_empty() {
                parsed.name = Some(t);
            }
        }
    }
    if parsed.announce.is_none() {
        if let Some(a) = h_announce {
            let a = if let Some(rest) = a.strip_prefix("base64:") {
                b64_text(rest).unwrap_or(rest.to_string())
            } else {
                a
            };
            if !a.is_empty() {
                parsed.announce = Some(a);
            }
        }
    }
    if let Some(u) = h_update {
        if let Ok(h) = u.trim().parse::<u64>() {
            parsed
                .info
                .get_or_insert_with(SubInfo::default)
                .update_hours = Some(h);
        }
    }
    if let Some(ui) = h_userinfo {
        let info = parse_userinfo(&ui);
        if info.total > 0 || info.used > 0 || info.expires.is_some() {
            let existing = parsed.info.get_or_insert_with(SubInfo::default);
            existing.used = info.used;
            existing.total = info.total;
            existing.expires = info.expires;
        }
    }
    if let Some(r) = h_routing {
        if r.eq_ignore_ascii_case("off") {
            // отключение маршрутизации провайдером — игнорируем в v0.1
        } else if !r.is_empty() {
            parsed.routing_links.insert(0, format!("routing:{}", r));
        }
    }
    if let Some(r) = h_autorouting {
        if !r.is_empty() {
            parsed.routing_links.insert(0, r);
        }
    }

    if parsed.links.is_empty() {
        return Err("в подписке не найдено поддерживаемых серверов".into());
    }

    let sub_id = hash_id(url, 12);
    let default_name = url
        .split("://")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .unwrap_or("Подписка")
        .to_string();
    let sub_name = parsed
        .name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_name);
    let sub_name: String = sub_name.chars().take(60).collect();

    let mut servers = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut errors = Vec::new();
    for link in &parsed.links {
        match parse_share_link(link, &sub_id, &sub_name) {
            Ok(s) => {
                if seen.insert(s.id.clone()) {
                    servers.push(s);
                }
            }
            Err(e) => {
                if errors.len() < 5 {
                    let short: String = link.chars().take(40).collect();
                    errors.push(format!("{short}…: {e}"));
                }
            }
        }
    }
    if servers.is_empty() {
        return Err(format!(
            "не удалось разобрать серверы подписки: {}",
            errors.join("; ")
        ));
    }

    Ok(FetchedSubscription {
        name: parsed.name,
        servers,
        info: parsed.info,
        announce: parsed.announce,
        routing_links: parsed.routing_links,
        errors,
    })
}

pub fn parse_raw_body(body: &str, source_name: &str) -> Result<Vec<Server>, String> {
    let parsed = parse_body(body);
    if parsed.links.is_empty() {
        return Err("в тексте не найдено ссылок серверов".into());
    }
    let source = hash_id(&format!("raw|{}", source_name), 12);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for link in &parsed.links {
        if let Ok(s) = parse_share_link(link, &source, source_name) {
            if seen.insert(s.id.clone()) {
                out.push(s);
            }
        }
    }
    if out.is_empty() {
        return Err("не удалось разобрать ссылки".into());
    }
    Ok(out)
}

pub fn new_subscription(name: String, url: String, fetched: FetchedSubscription) -> Subscription {
    let id = hash_id(&url, 12);
    let name = fetched
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(name);
    let name: String = name.chars().take(60).collect();
    let mut servers = fetched.servers;
    for s in &mut servers {
        s.source = id.clone();
        s.source_name = name.clone();
    }
    Subscription {
        id,
        name,
        url,
        servers,
        updated_at: now_unix(),
        info: fetched.info,
        announce: fetched.announce,
        routing_links: fetched.routing_links,
    }
}

pub fn detect_subscription_name(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .unwrap_or("Подписка")
        .to_string()
}

pub fn protocol_from_raw(raw: &str) -> Option<Protocol> {
    match detect_input(raw) {
        Ok(Detected::Server(_)) => parse_share_link(raw, "probe", "probe")
            .ok()
            .map(|s| s.protocol),
        _ => None,
    }
}
