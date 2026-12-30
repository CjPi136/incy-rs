use crate::link::outbound_for_raw;
use crate::model::{Server, Settings};
use serde_json::{json, Value};

const RU_SUFFIXES: [&str; 4] = ["ru", "su", "рф", "xn--p1ai"];

pub fn build_config(server: &Server, settings: &Settings, tun: bool) -> Result<Value, String> {
    let mut proxy = outbound_for_raw(&server.raw)?;
    proxy["tag"] = json!("proxy");

    let mut inbounds = vec![json!({
        "type": "mixed",
        "tag": "mixed-in",
        "listen": "127.0.0.1",
        "listen_port": settings.http_port,
    })];
    if tun {
        inbounds.push(json!({
            "type": "tun",
            "tag": "tun-in",
            "interface_name": "incyrs0",
            "address": ["172.19.0.1/30"],
            "mtu": 9000,
            "auto_route": true,
            "strict_route": true,
            "stack": "system",
        }));
    }

    let mut rules = vec![
        json!({ "action": "sniff" }),
        json!({ "protocol": "dns", "action": "hijack-dns" }),
    ];
    if settings.bypass_ru {
        rules.push(json!({ "ip_is_private": true, "outbound": "direct" }));
        rules.push(json!({ "domain_suffix": RU_SUFFIXES, "outbound": "direct" }));
    }

    let dns = if settings.bypass_ru {
        json!({
            "servers": [
                { "type": "udp", "tag": "dns-direct", "server": "77.88.8.8" },
                { "type": "https", "tag": "dns-proxy", "server": "1.1.1.1", "detour": "proxy" }
            ],
            "rules": [
                { "domain_suffix": RU_SUFFIXES, "server": "dns-direct" }
            ],
            "final": "dns-proxy",
            "strategy": "prefer_ipv4"
        })
    } else {
        json!({
            "servers": [
                { "type": "udp", "tag": "dns-direct", "server": "77.88.8.8" },
                { "type": "https", "tag": "dns-proxy", "server": "1.1.1.1", "detour": "proxy" }
            ],
            "final": "dns-proxy",
            "strategy": "prefer_ipv4"
        })
    };

    let config = json!({
        "log": { "level": "warn", "timestamp": false },
        "dns": dns,
        "inbounds": inbounds,
        "outbounds": [
            proxy,
            { "type": "direct", "tag": "direct" }
        ],
        "route": {
            "auto_detect_interface": true,
            "default_domain_resolver": "dns-direct",
            "final": "proxy",
            "rules": rules
        },
        "experimental": {
            "cache_file": { "enabled": false }
        }
    });
    Ok(config)
}

pub fn build_android_config(server: &Server, settings: &Settings) -> Result<Value, String> {
    let mut config = build_config(server, settings, true)?;
    if let Some(inbounds) = config.get_mut("inbounds").and_then(|v| v.as_array_mut()) {
        inbounds.retain(|item| item.get("type").and_then(|v| v.as_str()) == Some("tun"));
        if let Some(tun) = inbounds.first_mut().and_then(|v| v.as_object_mut()) {
            tun.remove("interface_name");
            tun.insert(
                "address".into(),
                json!(["172.19.0.1/30", "fdfe:dcba:9876::1/126"]),
            );
            tun.insert("mtu".into(), json!(9000));
            tun.insert("auto_route".into(), json!(true));
            tun.insert("strict_route".into(), json!(true));
            tun.insert("stack".into(), json!("mixed"));
        }
    }
    Ok(config)
}
