use crate::crypt1::decode_b64_auto;
use crate::model::{hash_id, Protocol, Server};
use serde_json::{json, Value};
use url::Url;

#[derive(Debug, Clone)]
pub enum Detected {
    Server(String),
    SubscriptionUrl(String),
    Crypt1 { url: String, name: Option<String> },
    Action(String),
    RawBody(String),
}

fn pct(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn clean_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return String::new();
    }
    cleaned.chars().take(80).collect()
}

fn fragment_name(frag: Option<&str>) -> Option<String> {
    let f = frag?;
    let decoded = pct(f);
    let name = decoded.split('?').next().unwrap_or(&decoded);
    let name = clean_name(name);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn qmap(u: &Url) -> Vec<(String, String)> {
    u.query_pairs()
        .map(|(k, v)| (k.to_lowercase(), v.into_owned()))
        .collect()
}

fn q<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn truthy(v: Option<&str>) -> bool {
    matches!(
        v.map(|s| s.to_lowercase()).as_deref(),
        Some("1") | Some("true") | Some("yes")
    )
}

fn u16_val(v: Option<&str>, default: u16) -> u16 {
    v.and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(default)
}

fn normalize_fp(fp: Option<&str>) -> String {
    let raw = fp.unwrap_or("").trim().to_lowercase();
    if raw.is_empty() {
        return "chrome".into();
    }
    match raw.as_str() {
        "chrome" | "firefox" | "safari" | "ios" | "android" | "edge" | "360" | "qq" | "random"
        | "randomized" => raw,
        "randomizednoalpn" => "randomized".into(),
        "unsafe" | "golang" | "hellogolang" => "chrome".into(),
        other if other.starts_with("hello") => other.to_string(),
        _ => "chrome".into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_tls(
    security: &str,
    sni: Option<&str>,
    fallback_host: &str,
    fp: Option<&str>,
    alpn: Option<&str>,
    insecure: bool,
    pbk: Option<&str>,
    sid: Option<&str>,
    spx: Option<&str>,
) -> Result<Option<Value>, String> {
    let sec = security.to_lowercase();
    if sec != "tls" && sec != "reality" && sec != "xtls" {
        return Ok(None);
    }
    let server_name = sni.filter(|s| !s.is_empty()).unwrap_or(fallback_host);
    let mut tls = json!({
        "enabled": true,
        "server_name": server_name,
        "utls": { "enabled": true, "fingerprint": normalize_fp(fp) },
    });
    if let Some(alpn) = alpn {
        let list: Vec<&str> = alpn
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            tls["alpn"] = json!(list);
        }
    }
    if insecure {
        tls["insecure"] = json!(true);
    }
    if sec == "reality" {
        let pbk = pbk.ok_or_else(|| "reality: missing pbk".to_string())?;
        let mut reality = json!({ "enabled": true, "public_key": pbk });
        if let Some(sid) = sid {
            reality["short_id"] = json!(sid);
        }
        if let Some(spx) = spx {
            reality["spider_x"] = json!(spx);
        }
        tls["reality"] = reality;
    }
    Ok(Some(tls))
}

fn build_transport(
    net: &str,
    path: Option<&str>,
    host: Option<&str>,
    service: Option<&str>,
) -> Result<Option<Value>, String> {
    let net = net.to_lowercase();
    match net.as_str() {
        "" | "tcp" | "raw" => Ok(None),
        "ws" => {
            let mut tr = json!({ "type": "ws", "path": path.unwrap_or("/") });
            if let Some(h) = host.filter(|h| !h.is_empty()) {
                tr["headers"] = json!({ "Host": h });
            }
            Ok(Some(tr))
        }
        "grpc" => {
            let svc = service.or(path).unwrap_or("");
            Ok(Some(json!({ "type": "grpc", "service_name": svc })))
        }
        "httpupgrade" => {
            let mut tr = json!({ "type": "httpupgrade", "path": path.unwrap_or("/") });
            if let Some(h) = host.filter(|h| !h.is_empty()) {
                tr["host"] = json!(h);
            }
            Ok(Some(tr))
        }
        "http" | "h2" => {
            let hosts: Vec<&str> = host
                .unwrap_or("")
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let mut tr = json!({ "type": "http", "path": path.unwrap_or("/") });
            if !hosts.is_empty() {
                tr["host"] = json!(hosts);
            }
            Ok(Some(tr))
        }
        "xhttp" | "splithttp" => {
            Err("транспорт xhttp/splithttp не поддерживается ядром sing-box".into())
        }
        "kcp" | "quic" => Err(format!("транспорт {net} не поддерживается ядром sing-box")),
        other => Err(format!("неизвестный транспорт {other}")),
    }
}

struct ParsedLink {
    protocol: Protocol,
    host: String,
    port: u16,
    name: String,
    outbound: Value,
}

fn parse_host_port(s: &str, default_port: u16) -> Result<(String, u16), String> {
    let s = s.trim().trim_end_matches('/');
    if let Some(rest) = s.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| "bad ipv6 host".to_string())?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Ok((host.to_string(), port));
    }
    if let Some((host, port)) = s.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return Ok((host.to_string(), port));
        }
    }
    Ok((s.to_string(), default_port))
}

fn parse_vless_or_trojan(raw: &str, protocol: Protocol) -> Result<ParsedLink, String> {
    let u = Url::parse(raw).map_err(|e| format!("URL: {e}"))?;
    let host = u.host_str().ok_or("нет хоста")?.to_string();
    let port = u.port().unwrap_or(443);
    let pairs = qmap(&u);
    let secret = pct(u.username());
    if secret.is_empty() {
        return Err("пустой uuid/пароль".into());
    }
    let security = q(&pairs, "security").unwrap_or("none");
    let net = q(&pairs, "type").or(q(&pairs, "net")).unwrap_or("tcp");
    let sni = q(&pairs, "sni").or(q(&pairs, "peer")).or(q(&pairs, "host"));
    let fp = q(&pairs, "fp").or(q(&pairs, "fingerprint"));
    let alpn = q(&pairs, "alpn");
    let insecure = truthy(q(&pairs, "allowinsecure").or(q(&pairs, "insecure")));
    let pbk = q(&pairs, "pbk").or(q(&pairs, "publickey"));
    let sid = q(&pairs, "sid").or(q(&pairs, "shortid"));
    let spx = q(&pairs, "spx");
    let path = q(&pairs, "path");
    let ws_host = q(&pairs, "host");
    let service = q(&pairs, "servicename");
    let flow = q(&pairs, "flow");

    let mut ob = match protocol {
        Protocol::Vless => {
            let mut ob = json!({
                "type": "vless",
                "tag": "proxy",
                "server": host,
                "server_port": port,
                "uuid": secret,
            });
            if let Some(flow) = flow {
                if !flow.is_empty() {
                    ob["flow"] = json!(flow);
                }
            }
            ob
        }
        Protocol::Trojan => json!({
            "type": "trojan",
            "tag": "proxy",
            "server": host,
            "server_port": port,
            "password": secret,
        }),
        _ => return Err("internal: wrong protocol".into()),
    };

    let effective_security = if protocol == Protocol::Trojan && q(&pairs, "security").is_none() {
        "tls"
    } else {
        security
    };
    if let Some(tls) = build_tls(
        effective_security,
        sni,
        &host,
        fp,
        alpn,
        insecure,
        pbk,
        sid,
        spx,
    )? {
        ob["tls"] = tls;
    }
    if let Some(tr) = build_transport(net, path, ws_host, service)? {
        ob["transport"] = tr;
    }
    let name = fragment_name(u.fragment()).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_vmess(raw: &str) -> Result<ParsedLink, String> {
    let after = raw.strip_prefix("vmess://").ok_or("not vmess")?;
    let (body, frag) = match after.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (after, None),
    };

    let (
        host,
        port,
        uuid,
        aid,
        scy,
        net,
        header_type,
        path,
        ws_host,
        tls_on,
        sni,
        alpn,
        fp,
        name_opt,
    ) = if body.contains('@') {
        let u = Url::parse(raw).map_err(|e| format!("URL: {e}"))?;
        let host = u.host_str().ok_or("нет хоста")?.to_string();
        let port = u.port().unwrap_or(443);
        let uuid = pct(u.username());
        let pairs = qmap(&u);
        let net = q(&pairs, "type")
            .or(q(&pairs, "net"))
            .unwrap_or("tcp")
            .to_string();
        let tls_raw = q(&pairs, "security").or(q(&pairs, "tls")).unwrap_or("none");
        let tls_on = matches!(
            tls_raw.to_lowercase().as_str(),
            "tls" | "xtls" | "1" | "true"
        );
        (
            host,
            port,
            uuid,
            u16_val(q(&pairs, "aid"), 0),
            q(&pairs, "scy").unwrap_or("auto").to_string(),
            net,
            q(&pairs, "headertype").unwrap_or("none").to_string(),
            q(&pairs, "path").unwrap_or("/").to_string(),
            q(&pairs, "host").map(|s| s.to_string()),
            tls_on,
            q(&pairs, "sni")
                .or(q(&pairs, "peer"))
                .map(|s| s.to_string()),
            q(&pairs, "alpn").map(|s| s.to_string()),
            q(&pairs, "fp").map(|s| s.to_string()),
            None,
        )
    } else {
        let bytes = decode_b64_auto(body)?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("vmess json: {e}"))?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let s_num = |k: &str| -> Option<u16> {
            v.get(k).and_then(|x| {
                x.as_u64()
                    .map(|n| n as u16)
                    .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
            })
        };
        let host = s("add");
        if host.is_empty() {
            return Err("vmess: нет адреса".into());
        }
        let port = s_num("port").unwrap_or(443);
        let uuid = s("id");
        if uuid.is_empty() {
            return Err("vmess: нет id".into());
        }
        let net = {
            let n = s("net");
            if n.is_empty() {
                "tcp".to_string()
            } else {
                n
            }
        };
        let mut scy = s("scy");
        if scy.is_empty() {
            scy = s("security");
        }
        let tls_raw = s("tls");
        let tls_on = !tls_raw.is_empty() && tls_raw != "none";
        (
            host,
            port,
            uuid,
            s_num("aid").unwrap_or(0),
            scy,
            net,
            s("type"),
            {
                let p = s("path");
                if p.is_empty() {
                    "/".to_string()
                } else {
                    p
                }
            },
            {
                let h = s("host");
                if h.is_empty() {
                    None
                } else {
                    Some(h)
                }
            },
            tls_on,
            {
                let x = s("sni");
                if x.is_empty() {
                    None
                } else {
                    Some(x)
                }
            },
            {
                let x = s("alpn");
                if x.is_empty() {
                    None
                } else {
                    Some(x)
                }
            },
            {
                let x = s("fp");
                if x.is_empty() {
                    None
                } else {
                    Some(x)
                }
            },
            {
                let p = s("ps");
                if p.is_empty() {
                    None
                } else {
                    Some(p)
                }
            },
        )
    };

    if uuid.is_empty() {
        return Err("vmess: пустой uuid".into());
    }
    let security = match scy.as_str() {
        "aes-128-gcm" | "chacha20-poly1305" | "none" | "zero" | "auto" => scy.as_str(),
        _ => "auto",
    };
    let mut ob = json!({
        "type": "vmess",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "uuid": uuid,
        "alter_id": aid,
        "security": security,
    });
    if tls_on {
        let tls = build_tls(
            "tls",
            sni.as_deref(),
            &host,
            fp.as_deref(),
            alpn.as_deref(),
            false,
            None,
            None,
            None,
        )?;
        if let Some(t) = tls {
            ob["tls"] = t;
        }
    }
    let tr_net = net.as_str();
    let transport_host = ws_host.as_deref();
    let body_path = if path.is_empty() {
        None
    } else {
        Some(path.as_str())
    };
    let svc = if tr_net.eq_ignore_ascii_case("grpc") {
        if path == "/" {
            None
        } else {
            Some(path.as_str())
        }
    } else {
        None
    };
    let _ = header_type;
    if let Some(tr) = build_transport(tr_net, body_path, transport_host, svc)? {
        ob["transport"] = tr;
    }
    let name = fragment_name(frag)
        .or_else(|| name_opt.map(|s| clean_name(&s)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Vmess,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_ss(raw: &str) -> Result<ParsedLink, String> {
    let after = raw.strip_prefix("ss://").ok_or("not ss")?;
    let (before_frag, frag) = match after.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (after, None),
    };
    let (body, query) = match before_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (before_frag, None),
    };
    if let Some(q) = query {
        for pair in q.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            if k.eq_ignore_ascii_case("plugin") && !v.is_empty() {
                let plugin = pct(v);
                if !plugin.is_empty() {
                    return Err(format!("Shadowsocks plugin не поддерживается: {plugin}"));
                }
            }
        }
    }

    let (method, password, host, port) = if let Some((userinfo, hostport)) = body.rsplit_once('@') {
        let ui = pct(userinfo);
        let creds = if ui.contains(':') {
            ui
        } else {
            let bytes = decode_b64_auto(&ui)?;
            String::from_utf8(bytes).map_err(|e| e.to_string())?
        };
        let (method, password) = creds
            .split_once(':')
            .ok_or_else(|| "ss: нет method:password".to_string())?;
        let (host, port) = parse_host_port(hostport, 8388)?;
        (method.to_string(), password.to_string(), host, port)
    } else {
        let bytes = decode_b64_auto(body)?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let text = text.trim();
        let (creds, hostport) = text
            .rsplit_once('@')
            .ok_or_else(|| "ss: плохой формат".to_string())?;
        let (method, password) = creds
            .split_once(':')
            .ok_or_else(|| "ss: нет method:password".to_string())?;
        let (host, port) = parse_host_port(hostport, 8388)?;
        (method.to_string(), password.to_string(), host, port)
    };
    if method.is_empty() || password.is_empty() || host.is_empty() {
        return Err("ss: неполные данные".into());
    }
    let ob = json!({
        "type": "shadowsocks",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "method": method,
        "password": password,
    });
    let name = fragment_name(frag).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Shadowsocks,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_hysteria2(raw: &str) -> Result<ParsedLink, String> {
    let u = Url::parse(raw).map_err(|e| format!("URL: {e}"))?;
    let host = u.host_str().ok_or("нет хоста")?.to_string();
    let port = u.port().unwrap_or(443);
    let pairs = qmap(&u);
    let password = {
        let p = pct(u.username());
        if p.is_empty() {
            q(&pairs, "auth").unwrap_or("").to_string()
        } else {
            p
        }
    };
    if password.is_empty() {
        return Err("hysteria2: пустой пароль".into());
    }
    let sni = q(&pairs, "sni").or(q(&pairs, "peer"));
    let insecure = truthy(q(&pairs, "insecure").or(q(&pairs, "allowinsecure")));
    let alpn = q(&pairs, "alpn");
    let mut tls = json!({
        "enabled": true,
        "server_name": sni.unwrap_or(&host),
    });
    if insecure {
        tls["insecure"] = json!(true);
    }
    if let Some(alpn) = alpn {
        let list: Vec<&str> = alpn
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            tls["alpn"] = json!(list);
        }
    }
    let mut ob = json!({
        "type": "hysteria2",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "password": password,
        "tls": tls,
    });
    if let Some(obfs) = q(&pairs, "obfs") {
        if obfs.eq_ignore_ascii_case("salamander") {
            let op = q(&pairs, "obfs-password")
                .or(q(&pairs, "obfs_password"))
                .or(q(&pairs, "obfspassword"))
                .unwrap_or("");
            if op.is_empty() {
                return Err("hysteria2: obfs=salamander без пароля".into());
            }
            ob["obfs"] = json!({ "type": "salamander", "password": op });
        }
    }
    let name = fragment_name(u.fragment()).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Hysteria2,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_socks(raw: &str) -> Result<ParsedLink, String> {
    let after = raw
        .strip_prefix("socks5://")
        .or_else(|| raw.strip_prefix("socks://"))
        .ok_or("not socks")?;
    let (before_frag, frag) = match after.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (after, None),
    };
    let body = before_frag.split('?').next().unwrap_or(before_frag);
    let (auth, hostport) = match body.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, body),
    };
    let (host, port) = parse_host_port(hostport, 1080)?;
    let mut ob = json!({
        "type": "socks",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "version": "5",
    });
    if let Some(a) = auth {
        let a = pct(a);
        let creds = if a.contains(':') {
            a
        } else {
            decode_b64_auto(&a)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or(a)
        };
        if let Some((user, pass)) = creds.split_once(':') {
            ob["username"] = json!(user);
            ob["password"] = json!(pass);
        } else if !creds.is_empty() {
            ob["username"] = json!(creds);
        }
    }
    let name = fragment_name(frag).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Socks,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_http_proxy(raw: &str) -> Result<ParsedLink, String> {
    let u = Url::parse(raw).map_err(|e| format!("URL: {e}"))?;
    let host = u.host_str().ok_or("нет хоста")?.to_string();
    let port = u.port().ok_or("нет порта")?;
    let username = pct(u.username());
    if username.is_empty() {
        return Err("http proxy: нет логина".into());
    }
    let password = pct(u.password().unwrap_or(""));
    let mut ob = json!({
        "type": "http",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "username": username,
    });
    if !password.is_empty() {
        ob["password"] = json!(password);
    }
    let name = fragment_name(u.fragment()).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Http,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_wireguard(raw: &str) -> Result<ParsedLink, String> {
    let after = raw
        .strip_prefix("wireguard://")
        .or_else(|| raw.strip_prefix("wg://"))
        .ok_or("not wireguard")?;
    let full = format!("http://{}", after);
    let u = Url::parse(&full).map_err(|e| format!("URL: {e}"))?;
    let host = u.host_str().ok_or("нет хоста")?.to_string();
    let port = u.port().unwrap_or(51820);
    let pairs = qmap(&u);
    let private_key = pct(u.username());
    if private_key.is_empty() {
        return Err("wireguard: нет приватного ключа".into());
    }
    let peer_public_key = q(&pairs, "publickey")
        .or(q(&pairs, "public_key"))
        .or(q(&pairs, "peer_public_key"))
        .ok_or("wireguard: нет publickey")?;
    let addresses: Vec<String> = pairs
        .iter()
        .filter(|(k, _)| k == "address")
        .flat_map(|(_, v)| v.split(',').map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    if addresses.is_empty() {
        return Err("wireguard: нет address".into());
    }
    let mut ob = json!({
        "type": "wireguard",
        "tag": "proxy",
        "server": host,
        "server_port": port,
        "private_key": private_key,
        "peer_public_key": peer_public_key,
        "local_address": addresses,
    });
    if let Some(psk) = q(&pairs, "presharedkey").or(q(&pairs, "psk")) {
        ob["pre_shared_key"] = json!(psk);
    }
    if let Some(mtu) = q(&pairs, "mtu").and_then(|s| s.parse::<u32>().ok()) {
        ob["mtu"] = json!(mtu);
    }
    if let Some(res) = q(&pairs, "reserved") {
        let nums: Vec<u8> = res
            .split(',')
            .filter_map(|s| s.trim().parse::<u8>().ok())
            .collect();
        if !nums.is_empty() {
            ob["reserved"] = json!(nums);
        }
    }
    let name = fragment_name(u.fragment()).unwrap_or_else(|| format!("{}:{}", host, port));
    Ok(ParsedLink {
        protocol: Protocol::Wireguard,
        host,
        port,
        name,
        outbound: ob,
    })
}

fn parse_any(raw: &str) -> Result<ParsedLink, String> {
    if raw.starts_with("vless://") {
        parse_vless_or_trojan(raw, Protocol::Vless)
    } else if raw.starts_with("trojan://") {
        parse_vless_or_trojan(raw, Protocol::Trojan)
    } else if raw.starts_with("vmess://") {
        parse_vmess(raw)
    } else if raw.starts_with("ss://") {
        parse_ss(raw)
    } else if raw.starts_with("hysteria2://") || raw.starts_with("hy2://") {
        parse_hysteria2(raw)
    } else if raw.starts_with("socks://") || raw.starts_with("socks5://") {
        parse_socks(raw)
    } else if raw.starts_with("wireguard://") || raw.starts_with("wg://") {
        parse_wireguard(raw)
    } else if raw.starts_with("http://") || raw.starts_with("https://") {
        parse_http_proxy(raw)
    } else if raw.starts_with("amneziawg://") || raw.starts_with("awg://") {
        Err("AmneziaWG не поддерживается ядром sing-box".into())
    } else {
        Err("неизвестная схема ссылки".into())
    }
}

pub fn parse_share_link(raw: &str, source: &str, source_name: &str) -> Result<Server, String> {
    let raw = raw.trim();
    let parsed = parse_any(raw)?;
    let id = hash_id(&format!("{}|{}", source, raw), 16);
    Ok(Server {
        id,
        name: parsed.name,
        protocol: parsed.protocol,
        host: parsed.host,
        port: parsed.port,
        raw: raw.to_string(),
        source: source.to_string(),
        source_name: source_name.to_string(),
        ping_ms: None,
    })
}

pub fn outbound_for_raw(raw: &str) -> Result<Value, String> {
    Ok(parse_any(raw.trim())?.outbound)
}

pub fn is_share_link(s: &str) -> bool {
    let s = s.trim();
    [
        "vless://",
        "vmess://",
        "trojan://",
        "ss://",
        "hysteria2://",
        "hy2://",
        "socks://",
        "socks5://",
        "wireguard://",
        "wg://",
        "amneziawg://",
        "awg://",
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

fn detect_inner(input: &str, depth: usize) -> Result<Detected, String> {
    if depth > 3 {
        return Err("слишком много вложенных ссылок".into());
    }
    let s = input.trim();
    if s.is_empty() {
        return Err("пустой ввод".into());
    }
    let lower = s.to_lowercase();

    if lower.starts_with("incy://crypt1/") {
        let payload = &s["incy://crypt1/".len()..];
        let c = crate::crypt1::decrypt_crypt1(&format!("incy://crypt1/{}", payload))?;
        return Ok(Detected::Crypt1 {
            url: c.url,
            name: c.name,
        });
    }

    if let Some(pos) = s.find("://") {
        let after = &s[pos + 3..];
        if after.starts_with("crypt1/") {
            let c = crate::crypt1::decrypt_crypt1(&format!("incy://{}", after))?;
            return Ok(Detected::Crypt1 {
                url: c.url,
                name: c.name,
            });
        }
        if let Some(rest) = after
            .strip_prefix("add/")
            .or_else(|| after.strip_prefix("import/"))
        {
            let rest = rest.trim();
            if rest.is_empty() {
                return Err("пустые данные в deep-link".into());
            }
            if is_share_link(rest)
                || rest.starts_with("incy://")
                || rest.starts_with("http://")
                || rest.starts_with("https://")
            {
                return detect_inner(rest, depth + 1);
            }
            if let Ok(bytes) = decode_b64_auto(rest) {
                if let Ok(text) = String::from_utf8(bytes) {
                    let t = text.trim();
                    if is_share_link(t) {
                        return Ok(Detected::Server(t.to_string()));
                    }
                    if t.contains("://") || t.contains('\n') {
                        return detect_inner(t, depth + 1);
                    }
                }
            }
            return Ok(Detected::RawBody(rest.to_string()));
        }
        if after == "connect" || after == "open" {
            return Ok(Detected::Action("connect".into()));
        }
        if after == "disconnect" || after == "close" {
            return Ok(Detected::Action("disconnect".into()));
        }
        if after == "toggle" {
            return Ok(Detected::Action("toggle".into()));
        }
        if after == "status" {
            return Ok(Detected::Action("status".into()));
        }
    }

    if is_share_link(s) {
        return Ok(Detected::Server(s.to_string()));
    }

    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Ok(u) = Url::parse(s) {
            let scheme = u.scheme();
            let has_port = u.port().is_some();
            let has_user = !u.username().is_empty();
            let path = u.path();
            if scheme == "http" && has_user && has_port && (path.is_empty() || path == "/") {
                return Ok(Detected::Server(s.to_string()));
            }
        }
        return Ok(Detected::SubscriptionUrl(s.to_string()));
    }

    if s.contains("://") || s.contains('\n') {
        return Ok(Detected::RawBody(s.to_string()));
    }
    Err("не удалось распознать ссылку".into())
}

pub fn detect_input(input: &str) -> Result<Detected, String> {
    let trimmed = input
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>');
    detect_inner(trimmed, 0)
}

pub fn looks_like_vpn_clipboard(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.len() > 200_000 {
        return false;
    }
    let low = s.to_lowercase();
    if low.starts_with("incy://") || is_share_link(s) {
        return true;
    }
    if s.contains("://crypt1/") {
        return true;
    }
    if (low.starts_with("http://") || low.starts_with("https://"))
        && !s.contains(char::is_whitespace)
    {
        if let Ok(u) = Url::parse(s) {
            let suspicious = u.username().is_empty()
                || !(u.scheme() == "http"
                    && u.port().is_some()
                    && (u.path().is_empty() || u.path() == "/"));
            if suspicious && u.host_str().is_some() {
                return true;
            }
        }
    }
    false
}
