use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use url::Url;
use vpn_core::link::{detect_input, is_share_link, looks_like_vpn_clipboard, Detected};
use vpn_core::model::{now_unix, AppData, Server, Settings};
use vpn_core::singbox::build_android_config;
use vpn_core::sub;

struct AndroidState {
    state_file: PathBuf,
    data: AppData,
    error: Option<String>,
    notice: Option<String>,
}

static STATE: OnceLock<Mutex<Option<AndroidState>>> = OnceLock::new();

fn state_lock() -> &'static Mutex<Option<AndroidState>> {
    STATE.get_or_init(|| Mutex::new(None))
}

impl AndroidState {
    fn load(state_file: PathBuf) -> Self {
        let data = fs::read_to_string(&state_file)
            .ok()
            .and_then(|s| serde_json::from_str::<AppData>(&s).ok())
            .unwrap_or_default();
        Self {
            state_file,
            data,
            error: None,
            notice: None,
        }
    }

    fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.state_file.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&self.data).map_err(|e| e.to_string())?;
        let tmp = self.state_file.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.state_file).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn ensure_selection(&mut self) {
        let valid = self
            .data
            .selected_server
            .as_deref()
            .map(|id| self.data.all_servers().iter().any(|s| s.id == id))
            .unwrap_or(false);
        if !valid {
            let servers = self.data.all_servers();
            let picked = servers
                .iter()
                .find(|s| s.raw.contains("type=ws") && s.raw.contains("security=tls"))
                .or_else(|| servers.iter().find(|s| s.raw.starts_with("hysteria2://")))
                .or_else(|| servers.first());
            self.data.selected_server = picked.map(|s| s.id.clone());
        }
    }

    fn import_text(&mut self, input: &str) -> Result<(String, Option<String>), String> {
        let text = input.trim();
        if text.is_empty() {
            return Err("Пустая ссылка".into());
        }
        match detect_input(text)? {
            Detected::Server(raw) => {
                let server = vpn_core::link::parse_share_link(&raw, "manual", "Вручную")?;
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
                    return Ok((format!("Сервер «{name}» уже добавлен"), None));
                }
                self.data.manual_servers.push(server);
                if self.data.selected_server.is_none() {
                    self.data.selected_server =
                        self.data.manual_servers.last().map(|s| s.id.clone());
                }
                self.save()?;
                Ok((format!("Сервер «{name}» добавлен"), None))
            }
            Detected::SubscriptionUrl(url) => {
                self.add_subscription_url(&url, None).map(|s| (s, None))
            }
            Detected::Crypt1 { url, name } => {
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.add_subscription_url(&url, name).map(|s| (s, None))
                } else {
                    self.import_text(&url)
                }
            }
            Detected::RawBody(body) => {
                let servers = sub::parse_raw_body(&body, "Вручную")?;
                let mut count = 0usize;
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
                    if first_id.is_none() {
                        first_id = Some(s.id.clone());
                    }
                    self.data.manual_servers.push(s);
                    count += 1;
                }
                if self.data.selected_server.is_none() {
                    self.data.selected_server = first_id;
                }
                self.save()?;
                if count == 0 {
                    Ok(("Серверы уже добавлены".into(), None))
                } else {
                    Ok((format!("Добавлено серверов: {count}"), None))
                }
            }
            Detected::Action(action) => {
                let msg = match action.as_str() {
                    "connect" => "Подключение".to_string(),
                    "disconnect" => "Отключение".to_string(),
                    "toggle" => "Переключение".to_string(),
                    _ => {
                        return Ok((
                            "Готово".into(),
                            Some(format!("status:{}", self.data.selected_server.is_some())),
                        ))
                    }
                };
                Ok((msg, Some(action)))
            }
        }
    }

    fn add_subscription_url(
        &mut self,
        url: &str,
        name_hint: Option<String>,
    ) -> Result<String, String> {
        let mut fetched = sub::fetch_subscription(url)?;
        let skipped = fetched.errors.len();
        if fetched.servers.is_empty() {
            let extra = if skipped > 0 {
                format!(" (пропущено неподдерживаемых: {skipped})")
            } else {
                String::new()
            };
            return Err(format!("В подписке нет подходящих серверов{extra}"));
        }
        if fetched.name.is_none() {
            fetched.name = name_hint.filter(|s| !s.trim().is_empty());
        }
        let fetched_name = fetched.name.clone();
        let count = fetched.servers.len();
        let default_name = fetched_name
            .clone()
            .unwrap_or_else(|| sub::detect_subscription_name(url));
        let sub = sub::new_subscription(default_name, url.to_string(), fetched);
        let sub_id = sub.id.clone();
        let name = sub.name.clone();
        if let Some(existing) = self.data.subscriptions.iter_mut().find(|s| s.url == url) {
            existing.name = sub.name;
            existing.servers = sub.servers;
            existing.updated_at = sub.updated_at;
            existing.info = sub.info;
            existing.announce = sub.announce;
            existing.routing_links = sub.routing_links;
        } else {
            self.data.subscriptions.push(sub);
        }
        self.ensure_selection();
        if self.data.selected_server.is_none() {
            self.data.selected_server = self
                .data
                .subscriptions
                .iter()
                .find(|s| s.id == sub_id)
                .and_then(|s| s.servers.first())
                .map(|s| s.id.clone());
        }
        self.save()?;
        let mut msg = format!("Подписка «{name}»: {count} серверов");
        if skipped > 0 {
            msg.push_str(&format!(", пропущено: {skipped}"));
        }
        Ok(msg)
    }

    fn refresh_subscription(&mut self, id: &str) -> Result<String, String> {
        let Some(sub_item) = self.data.subscriptions.iter().find(|s| s.id == id) else {
            return Err("подписка не найдена".into());
        };
        let url = sub_item.url.clone();
        let old_name = sub_item.name.clone();
        let mut fetched = sub::fetch_subscription(&url)?;
        if fetched.name.is_none() {
            fetched.name = Some(old_name);
        }
        let skipped = fetched.errors.len();
        let count = fetched.servers.len();
        if count == 0 {
            return Err("В подписке нет подходящих серверов".into());
        }
        let fresh = sub::new_subscription(sub::detect_subscription_name(&url), url, fetched);
        if let Some(existing) = self.data.subscriptions.iter_mut().find(|s| s.id == id) {
            existing.name = fresh.name;
            existing.servers = fresh.servers;
            existing.updated_at = fresh.updated_at;
            existing.info = fresh.info;
            existing.announce = fresh.announce;
            existing.routing_links = fresh.routing_links;
        }
        self.ensure_selection();
        self.save()?;
        let mut msg = format!("Обновлено: {count} серверов");
        if skipped > 0 {
            msg.push_str(&format!(", пропущено: {skipped}"));
        }
        Ok(msg)
    }

    fn refresh_all(&mut self) -> Result<String, String> {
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

    fn snapshot(&self) -> Value {
        let servers: Vec<Value> = self
            .data
            .all_servers()
            .into_iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "protocol": s.protocol.label(),
                    "protocolRaw": s.protocol,
                    "detail": s.detail(),
                    "host": s.host,
                    "port": s.port,
                    "source": s.source,
                    "sourceName": s.source_name,
                    "manual": s.source.is_empty() || s.source == "manual",
                })
            })
            .collect();
        let subscriptions: Vec<Value> = self
            .data
            .subscriptions
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "url": s.url,
                    "count": s.servers.len(),
                    "updatedAt": s.updated_at,
                    "used": s.info.as_ref().map(|i| i.used).unwrap_or(0),
                    "total": s.info.as_ref().map(|i| i.total).unwrap_or(0),
                    "expires": s.info.as_ref().and_then(|i| i.expires),
                    "announce": s.announce,
                })
            })
            .collect();
        json!({
            "selectedId": self.data.selected_server,
            "servers": servers,
            "subscriptions": subscriptions,
            "settings": self.data.settings,
            "error": self.error,
            "notice": self.notice,
            "now": now_unix(),
            "coreVersion": "sing-box 1.14.10 (libbox)",
        })
    }
}

fn with_state<F: FnOnce(&mut AndroidState) -> Result<Value, String>>(f: F) -> Value {
    let mut guard = match state_lock().lock() {
        Ok(g) => g,
        Err(_) => return json!({"ok": false, "error": "state poisoned"}),
    };
    let Some(st) = guard.as_mut() else {
        return json!({"ok": false, "error": "not initialized"});
    };
    match f(st) {
        Ok(v) => v,
        Err(e) => {
            st.error = Some(e.clone());
            json!({"ok": false, "error": e})
        }
    }
}

fn snapshot_value() -> Value {
    with_state(|st| Ok(st.snapshot()))
}

fn jstring_from(env: &mut JNIEnv, text: String) -> jstring {
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn read_jstring(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(String::from).unwrap_or_default()
}

fn snapshot_json(env: &mut JNIEnv) -> jstring {
    jstring_from(env, snapshot_value().to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_init(
    mut env: JNIEnv,
    _class: JClass,
    data_dir: JString,
) -> jstring {
    let dir = read_jstring(&mut env, &data_dir);
    let state_file = PathBuf::from(dir).join("state.json");
    let state = AndroidState::load(state_file);
    if let Ok(mut guard) = state_lock().lock() {
        *guard = Some(state);
    }
    snapshot_json(&mut env)
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_snapshot(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    snapshot_json(&mut env)
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_importText(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) -> jstring {
    let input = read_jstring(&mut env, &text);
    let result = with_state(|st| {
        st.error = None;
        match st.import_text(&input) {
            Ok((msg, action)) => {
                st.notice = Some(msg.clone());
                Ok(json!({
                    "ok": true,
                    "message": msg,
                    "action": action,
                    "selectedId": st.data.selected_server,
                    "autoConnect": st.data.settings.auto_connect,
                    "snapshot": st.snapshot(),
                }))
            }
            Err(e) => Err(e),
        }
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_refreshAll(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let result = with_state(|st| {
        st.error = None;
        match st.refresh_all() {
            Ok(msg) => {
                st.notice = Some(msg.clone());
                Ok(json!({"ok": true, "message": msg, "snapshot": st.snapshot()}))
            }
            Err(e) => Err(e),
        }
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_refreshSubscription(
    mut env: JNIEnv,
    _class: JClass,
    id: JString,
) -> jstring {
    let id = read_jstring(&mut env, &id);
    let result = with_state(|st| {
        st.error = None;
        match st.refresh_subscription(&id) {
            Ok(msg) => {
                st.notice = Some(msg.clone());
                Ok(json!({"ok": true, "message": msg, "snapshot": st.snapshot()}))
            }
            Err(e) => Err(e),
        }
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_removeSubscription(
    mut env: JNIEnv,
    _class: JClass,
    id: JString,
) -> jstring {
    let id = read_jstring(&mut env, &id);
    let result = with_state(|st| {
        let was_selected = st
            .data
            .selected_server
            .as_deref()
            .map(|sel| {
                st.data
                    .subscriptions
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.servers.iter().any(|v| v.id == sel))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        st.data.subscriptions.retain(|s| s.id != id);
        st.ensure_selection();
        st.save()?;
        st.notice = Some("Подписка удалена".into());
        Ok(json!({"ok": true, "wasSelected": was_selected, "snapshot": st.snapshot()}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_removeServer(
    mut env: JNIEnv,
    _class: JClass,
    id: JString,
) -> jstring {
    let id = read_jstring(&mut env, &id);
    let result = with_state(|st| {
        let was_selected = st.data.selected_server.as_deref() == Some(id.as_str());
        st.data.remove_server(&id);
        st.ensure_selection();
        st.save()?;
        st.notice = Some("Сервер удалён".into());
        Ok(json!({"ok": true, "wasSelected": was_selected, "snapshot": st.snapshot()}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_selectServer(
    mut env: JNIEnv,
    _class: JClass,
    id: JString,
) -> jstring {
    let id = read_jstring(&mut env, &id);
    let result = with_state(|st| {
        if !st.data.all_servers().iter().any(|s| s.id == id) {
            return Err("сервер не найден".into());
        }
        st.data.selected_server = Some(id.clone());
        st.save()?;
        st.error = None;
        st.notice = None;
        Ok(json!({"ok": true, "snapshot": st.snapshot()}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_setBoolSetting(
    mut env: JNIEnv,
    _class: JClass,
    key: JString,
    value: jboolean,
) -> jstring {
    let key = read_jstring(&mut env, &key);
    let enabled = value == JNI_TRUE;
    let result = with_state(|st| {
        match key.as_str() {
            "auto_clipboard" => st.data.settings.auto_clipboard = enabled,
            "auto_connect" => st.data.settings.auto_connect = enabled,
            "bypass_ru" => st.data.settings.bypass_ru = enabled,
            "system_proxy" => st.data.settings.system_proxy = enabled,
            "tun_mode" => st.data.settings.tun_mode = enabled,
            other => return Err(format!("unknown setting: {other}")),
        }
        st.save()?;
        st.notice = Some("Настройки сохранены".into());
        Ok(json!({"ok": true, "snapshot": st.snapshot()}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_clearMessages(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let result = with_state(|st| {
        st.error = None;
        st.notice = None;
        Ok(json!({"ok": true, "snapshot": st.snapshot()}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_buildConfig(
    mut env: JNIEnv,
    _class: JClass,
    server_id: JString,
) -> jstring {
    let id = read_jstring(&mut env, &server_id);
    let result = with_state(|st| {
        let id = if id.is_empty() {
            st.data
                .selected_server
                .clone()
                .ok_or_else(|| "Сервер не выбран".to_string())?
        } else {
            id
        };
        let server = st
            .data
            .all_servers()
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| "Сервер не найден".to_string())?;
        let mut settings = st.data.settings.clone();
        settings.tun_mode = true;
        settings.system_proxy = false;
        let config = build_android_config(&server, &settings)?;
        Ok(json!({"ok": true, "config": config.to_string(), "server": server.name}))
    });
    jstring_from(&mut env, result.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_shouldAutoImport(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) -> jboolean {
    let text = read_jstring(&mut env, &text);
    let t = text.trim();
    let should = if !looks_like_vpn_clipboard(t) {
        false
    } else {
        let low = t.to_lowercase();
        if low.starts_with("incy://") || is_share_link(t) || t.contains("://crypt1/") {
            true
        } else if let Ok(u) = Url::parse(t) {
            let mut skip = false;
            if let Some(host) = u.host_str() {
                let h = host.trim_start_matches("www.").to_lowercase();
                const IGNORE: [&str; 16] = [
                    "google.com",
                    "youtube.com",
                    "youtu.be",
                    "github.com",
                    "t.me",
                    "telegram.org",
                    "vk.com",
                    "yandex.ru",
                    "ya.ru",
                    "wikipedia.org",
                    "discord.com",
                    "instagram.com",
                    "x.com",
                    "twitter.com",
                    "ozon.ru",
                    "wildberries.ru",
                ];
                skip = IGNORE
                    .iter()
                    .any(|d| h == *d || h.ends_with(&format!(".{d}")));
            }
            !skip
        } else {
            false
        }
    };
    if should {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_org_incy_rs_Native_coreVersion(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    jstring_from(&mut env, "sing-box 1.14.10 (libbox)".into())
}

#[allow(dead_code)]
fn _unused(_: jint, _: Server, _: Settings) {}
