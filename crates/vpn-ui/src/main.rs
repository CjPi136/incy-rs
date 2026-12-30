slint::include_modules!();

use crossbeam_channel::{unbounded, Receiver, Sender};
use slint::{Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;
use vpn_core::backend::{ping_server, Backend, ImportOutcome, Snapshot};
use vpn_core::link::{is_share_link, looks_like_vpn_clipboard};
use vpn_core::model::{now_unix, Settings};

#[derive(Debug)]
enum UiCmd {
    Import { text: String, auto: bool },
    ToggleConnect,
    SelectServer(String),
    RemoveServer(String),
    RefreshAll,
    RefreshSub(String),
    RemoveSub(String),
    SetAutoClipboard(bool),
    SetAutoConnect(bool),
    SetBypassRu(bool),
    SetSystemProxy(bool),
    SetTun(bool),
    ClearMessages,
}

#[derive(Debug)]
enum WorkerMsg {
    Ui(UiCmd),
    PingResult(String, Option<u32>),
}

enum WorkerEvent {
    Snapshot(Snapshot),
    Ping {
        id: String,
        ms: Option<u32>,
    },
    ImportDone {
        auto: bool,
        result: Result<String, String>,
    },
}

fn send_snapshot(backend: &mut Backend, tx: &Sender<WorkerEvent>) {
    let _ = tx.send(WorkerEvent::Snapshot(backend.snapshot()));
}

fn spawn_pings(servers: Vec<vpn_core::Server>, tx: Sender<WorkerMsg>) {
    if servers.is_empty() {
        return;
    }
    let queue = Arc::new(Mutex::new(servers));
    for _ in 0..16 {
        let queue = queue.clone();
        let tx = tx.clone();
        std::thread::spawn(move || loop {
            let next = { queue.lock().ok().and_then(|mut q| q.pop()) };
            let Some(server) = next else { break };
            let ms = ping_server(&server);
            if tx.send(WorkerMsg::PingResult(server.id, ms)).is_err() {
                break;
            }
        });
    }
}

fn spawn_all_pings(backend: &mut Backend, ping_tx: &Sender<WorkerMsg>) {
    let servers = backend.snapshot().servers;
    spawn_pings(servers, ping_tx.clone());
}

fn worker_loop(rx: Receiver<WorkerMsg>, ping_tx: Sender<WorkerMsg>, ev_tx: Sender<WorkerEvent>) {
    let mut backend = Backend::new();
    send_snapshot(&mut backend, &ev_tx);

    if let Some(label) = backend.maybe_auto_refresh() {
        backend.busy = Some(label);
        send_snapshot(&mut backend, &ev_tx);
        match backend.refresh_all() {
            Ok(msg) => backend.notice = Some(msg),
            Err(e) => backend.notice = Some(format!("Автообновление подписок: {e}")),
        }
        backend.busy = None;
        send_snapshot(&mut backend, &ev_tx);
    }
    spawn_all_pings(&mut backend, &ping_tx);

    let mut last_core_state = backend.is_connected();
    let mut last_auto_check = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(WorkerMsg::PingResult(id, ms)) => {
                backend.set_ping(&id, ms);
                let _ = ev_tx.send(WorkerEvent::Ping { id, ms });
            }
            Ok(WorkerMsg::Ui(cmd)) => match cmd {
                UiCmd::Import { text, auto } => {
                    backend.busy = Some("Импорт…".into());
                    backend.error = None;
                    backend.notice = None;
                    send_snapshot(&mut backend, &ev_tx);
                    let result = backend.import_text(&text);
                    backend.busy = None;
                    match result {
                        Ok(outcome) => {
                            let desc = match &outcome {
                                ImportOutcome::Subscription { .. }
                                | ImportOutcome::Server { .. } => outcome.describe(),
                                ImportOutcome::Action(a) => a.clone(),
                            };
                            if backend.error.is_none() {
                                let connected = backend.is_connected();
                                backend.notice = Some(if connected {
                                    format!("{desc} · подключено")
                                } else {
                                    desc.clone()
                                });
                            } else {
                                backend.notice = Some(desc.clone());
                            }
                            let _ = ev_tx.send(WorkerEvent::ImportDone {
                                auto,
                                result: Ok(desc),
                            });
                            send_snapshot(&mut backend, &ev_tx);
                            spawn_all_pings(&mut backend, &ping_tx);
                        }
                        Err(e) => {
                            if auto {
                                backend.error = None;
                                backend.notice = Some(format!("Из буфера: {e}"));
                            } else {
                                backend.error = Some(e.clone());
                                backend.notice = None;
                            }
                            let _ = ev_tx.send(WorkerEvent::ImportDone {
                                auto,
                                result: Err(e),
                            });
                            send_snapshot(&mut backend, &ev_tx);
                        }
                    }
                }
                UiCmd::ToggleConnect => {
                    let was_connected = backend.is_connected();
                    backend.busy = Some(
                        if was_connected {
                            "Отключение…"
                        } else {
                            "Подключение…"
                        }
                        .into(),
                    );
                    backend.error = None;
                    backend.notice = None;
                    send_snapshot(&mut backend, &ev_tx);
                    let res = backend.toggle_connect();
                    backend.busy = None;
                    if let Err(e) = res {
                        backend.error = Some(e);
                    }
                    send_snapshot(&mut backend, &ev_tx);
                }
                UiCmd::SelectServer(id) => {
                    match backend.select_server(&id) {
                        Ok(()) => {
                            backend.error = None;
                            backend.notice = None;
                        }
                        Err(e) => backend.error = Some(e),
                    }
                    send_snapshot(&mut backend, &ev_tx);
                }
                UiCmd::RemoveServer(id) => {
                    if let Err(e) = backend.remove_server(&id) {
                        backend.error = Some(e);
                    }
                    send_snapshot(&mut backend, &ev_tx);
                }
                UiCmd::RefreshAll => {
                    backend.busy = Some("Обновление подписок…".into());
                    backend.error = None;
                    send_snapshot(&mut backend, &ev_tx);
                    let res = backend.refresh_all();
                    backend.busy = None;
                    match res {
                        Ok(msg) => {
                            backend.notice = Some(msg);
                            backend.error = None;
                        }
                        Err(e) => backend.error = Some(e),
                    }
                    send_snapshot(&mut backend, &ev_tx);
                    spawn_all_pings(&mut backend, &ping_tx);
                }
                UiCmd::RefreshSub(id) => {
                    backend.busy = Some("Обновление подписки…".into());
                    backend.error = None;
                    send_snapshot(&mut backend, &ev_tx);
                    let res = backend.refresh_subscription(&id);
                    backend.busy = None;
                    match res {
                        Ok(msg) => {
                            backend.notice = Some(msg);
                            backend.error = None;
                        }
                        Err(e) => backend.error = Some(e),
                    }
                    send_snapshot(&mut backend, &ev_tx);
                    spawn_all_pings(&mut backend, &ping_tx);
                }
                UiCmd::RemoveSub(id) => {
                    if let Err(e) = backend.remove_subscription(&id) {
                        backend.error = Some(e);
                    } else {
                        backend.notice = Some("Подписка удалена".into());
                    }
                    send_snapshot(&mut backend, &ev_tx);
                }
                UiCmd::SetAutoClipboard(v) => {
                    apply_setting(&mut backend, &ev_tx, |s| s.auto_clipboard = v);
                }
                UiCmd::SetAutoConnect(v) => {
                    apply_setting(&mut backend, &ev_tx, |s| s.auto_connect = v);
                }
                UiCmd::SetBypassRu(v) => {
                    apply_setting(&mut backend, &ev_tx, |s| s.bypass_ru = v);
                }
                UiCmd::SetSystemProxy(v) => {
                    apply_setting(&mut backend, &ev_tx, |s| s.system_proxy = v);
                }
                UiCmd::SetTun(v) => {
                    apply_setting(&mut backend, &ev_tx, |s| s.tun_mode = v);
                }
                UiCmd::ClearMessages => {
                    backend.clear_messages();
                    send_snapshot(&mut backend, &ev_tx);
                }
            },
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                let now_connected = backend.is_connected();
                if now_connected != last_core_state {
                    last_core_state = now_connected;
                    send_snapshot(&mut backend, &ev_tx);
                }
                if last_auto_check.elapsed() >= Duration::from_secs(60) {
                    last_auto_check = Instant::now();
                    if backend.maybe_auto_refresh().is_some() {
                        backend.busy = Some("Обновление подписок…".into());
                        send_snapshot(&mut backend, &ev_tx);
                        let res = backend.refresh_all();
                        backend.busy = None;
                        match res {
                            Ok(msg) => backend.notice = Some(msg),
                            Err(e) => backend.notice = Some(format!("Автообновление: {e}")),
                        }
                        send_snapshot(&mut backend, &ev_tx);
                        spawn_all_pings(&mut backend, &ping_tx);
                        last_core_state = backend.is_connected();
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = backend.disconnect();
}

fn apply_setting<F: FnOnce(&mut Settings)>(
    backend: &mut Backend,
    ev_tx: &Sender<WorkerEvent>,
    f: F,
) {
    let mut new_settings = backend.data.settings.clone();
    f(&mut new_settings);
    backend.error = None;
    let res = backend.apply_settings(new_settings);
    if let Err(e) = res {
        backend.error = Some(e);
    }
    send_snapshot(backend, ev_tx);
}

struct UiState {
    connected: bool,
    busy: bool,
    connected_at: Option<i64>,
    selected_id: String,
    server_rows: Vec<ServerRow>,
    last_clipboard: String,
    clipboard_checked: bool,
    last_uptime: i64,
    clipboard: Option<arboard::Clipboard>,
}

fn human_bytes(n: u64) -> String {
    if n == 0 {
        return "0 Б".into();
    }
    const UNITS: [&str; 4] = ["Б", "КБ", "МБ", "ГБ"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", n, UNITS[i])
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

fn format_ts(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d.%m %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn format_uptime(seconds: i64) -> String {
    let s = seconds.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{sec:02}")
    } else {
        format!("{m:02}:{sec:02}")
    }
}

fn build_rows(snap: &Snapshot) -> Vec<ServerRow> {
    let mut rows = Vec::new();
    let mut groups: Vec<(String, String)> = snap
        .subscriptions
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    groups.push(("manual".into(), "Вручную".into()));

    for (gid, gname) in groups {
        let items: Vec<&vpn_core::Server> = snap
            .servers
            .iter()
            .filter(|s| {
                if gid == "manual" {
                    s.source.is_empty() || s.source == "manual"
                } else {
                    s.source == gid
                }
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        rows.push(ServerRow {
            id: gid.clone().into(),
            name: gname.clone().into(),
            protocol: "".into(),
            detail: format!("{} серверов", items.len()).into(),
            group: "".into(),
            ping: "".into(),
            selected: false,
            is_group: true,
            removable: false,
        });
        for s in items {
            let selected = snap.selected_id.as_deref() == Some(s.id.as_str());
            let ping = match s.ping_ms {
                Some(ms) => format!("{ms} мс"),
                None => "—".into(),
            };
            rows.push(ServerRow {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                protocol: s.protocol.label().into(),
                detail: s.detail().into(),
                group: gname.clone().into(),
                ping: ping.into(),
                selected,
                is_group: false,
                removable: s.source.is_empty() || s.source == "manual",
            });
        }
    }
    rows
}

fn build_subs(snap: &Snapshot) -> Vec<SubRow> {
    let now = now_unix();
    snap.subscriptions
        .iter()
        .map(|s| {
            let mut meta = format!("{} серверов", s.count);
            if s.total > 0 {
                meta.push_str(&format!(
                    " · {} / {}",
                    human_bytes(s.used),
                    human_bytes(s.total)
                ));
            }
            if let Some(exp) = s.expires {
                if exp > 0 {
                    let d = chrono::DateTime::from_timestamp(exp, 0)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%d.%m.%Y")
                                .to_string()
                        })
                        .unwrap_or_default();
                    if exp * 1000 < now * 1000 {
                        meta.push_str(" · истекла");
                    } else {
                        meta.push_str(&format!(" · до {d}"));
                    }
                }
            }
            SubRow {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                url: s.url.clone().into(),
                meta: meta.into(),
                updated: format_ts(s.updated_at).into(),
            }
        })
        .collect()
}

fn apply_snapshot(
    ui: &AppWindow,
    state: &mut UiState,
    snap: Snapshot,
    servers_model: &Rc<VecModel<ServerRow>>,
    subs_model: &Rc<VecModel<SubRow>>,
) {
    state.connected = snap.connected;
    state.busy = snap.busy.is_some();
    state.connected_at = snap.connected_at;
    state.selected_id = snap.selected_id.clone().unwrap_or_default();

    ui.set_connected(snap.connected);
    ui.set_busy(state.busy);
    ui.set_busy_text(snap.busy.clone().unwrap_or_default().into());

    if let Some(busy) = &snap.busy {
        ui.set_status_line(busy.to_uppercase().into());
        ui.set_status_sub("Подождите…".into());
    } else if snap.connected {
        ui.set_status_line("ЗАЩИЩЕНО".into());
        let elapsed = snap
            .connected_at
            .map(|t| format_uptime(now_unix() - t))
            .unwrap_or_default();
        ui.set_status_sub(format!("Подключено · {elapsed}").into());
        state.last_uptime = now_unix();
    } else {
        ui.set_status_line("НЕ ПОДКЛЮЧЕНО".into());
        ui.set_status_sub("Нажмите кнопку, чтобы подключиться".into());
    }

    ui.set_error_text(snap.error.clone().unwrap_or_default().into());
    ui.set_notice_text(snap.notice.clone().unwrap_or_default().into());

    let selected = snap
        .selected_id
        .as_deref()
        .and_then(|id| snap.servers.iter().find(|s| s.id == id))
        .or_else(|| snap.servers.first());
    if let Some(s) = selected {
        ui.set_selected_name(s.name.clone().into());
        ui.set_selected_proto(s.protocol.label().into());
        ui.set_selected_detail(s.detail().into());
        ui.set_selected_ping(
            s.ping_ms
                .map(|ms| format!("{ms} мс"))
                .unwrap_or_default()
                .into(),
        );
    } else {
        ui.set_selected_name("Сервер не выбран".into());
        ui.set_selected_proto("".into());
        ui.set_selected_detail(if snap.subscriptions.is_empty() {
            "Добавьте подписку или ссылку".into()
        } else {
            "".into()
        });
        ui.set_selected_ping("".into());
    }

    ui.set_auto_clipboard(snap.settings.auto_clipboard);
    ui.set_auto_connect(snap.settings.auto_connect);
    ui.set_bypass_ru(snap.settings.bypass_ru);
    ui.set_system_proxy(snap.settings.system_proxy);
    ui.set_tun_mode(snap.settings.tun_mode);
    ui.set_proxy_addr(snap.proxy_addr.clone().into());
    let core_version = match &snap.core_version {
        Some(v) => v.clone(),
        None => "sing-box не найден (скачается при подключении)".into(),
    };
    ui.set_core_version(core_version.into());
    ui.set_core_path(snap.core_path.clone().unwrap_or_default().into());
    ui.set_server_count(snap.servers.len() as i32);

    state.server_rows = build_rows(&snap);
    servers_model.set_vec(state.server_rows.clone());
    subs_model.set_vec(build_subs(&snap));
}

fn clipboard_should_auto(text: &str) -> bool {
    let t = text.trim();
    if !looks_like_vpn_clipboard(t) {
        return false;
    }
    let low = t.to_lowercase();
    if low.starts_with("incy://") || is_share_link(t) || t.contains("://crypt1/") {
        return true;
    }
    if let Ok(u) = Url::parse(t) {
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
            if IGNORE
                .iter()
                .any(|d| h == *d || h.ends_with(&format!(".{d}")))
            {
                return false;
            }
        }
        return true;
    }
    false
}

fn main() {
    let _ = slint::BackendSelector::new()
        .backend_name("winit-software".into())
        .select();
    let ui = AppWindow::new().unwrap();
    let (cmd_tx, cmd_rx) = unbounded::<WorkerMsg>();
    let (ev_tx, ev_rx) = unbounded::<WorkerEvent>();
    let ping_tx = cmd_tx.clone();
    std::thread::spawn(move || worker_loop(cmd_rx, ping_tx, ev_tx));

    let servers_model = Rc::new(VecModel::<ServerRow>::default());
    ui.set_servers(ModelRc::from(servers_model.clone()));
    let subs_model = Rc::new(VecModel::<SubRow>::default());
    ui.set_subs(ModelRc::from(subs_model.clone()));

    let state = Rc::new(RefCell::new(UiState {
        connected: false,
        busy: false,
        connected_at: None,
        selected_id: String::new(),
        server_rows: Vec::new(),
        last_clipboard: String::new(),
        clipboard_checked: false,
        last_uptime: 0,
        clipboard: None,
    }));

    let tx_clone = cmd_tx.clone();
    ui.on_toggle_connect(move || {
        let _ = tx_clone.send(WorkerMsg::Ui(UiCmd::ToggleConnect));
    });

    {
        let tx = cmd_tx.clone();
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_paste_import(move || {
            let text = arboard::Clipboard::new()
                .ok()
                .and_then(|mut c| c.get_text().ok())
                .unwrap_or_default();
            let t = text.trim().to_string();
            if t.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_import_message("Буфер обмена пуст".into());
                    ui.set_import_text("".into());
                    ui.set_show_import(true);
                }
                return;
            }
            state.borrow_mut().last_clipboard = t.clone();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_notice_text("Импортирую из буфера…".into());
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::Import {
                text: t,
                auto: false,
            }));
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_open_import(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let clip = arboard::Clipboard::new()
                .ok()
                .and_then(|mut c| c.get_text().ok())
                .unwrap_or_default();
            let t = clip.trim().to_string();
            if !t.is_empty() && looks_like_vpn_clipboard(&t) {
                ui.set_import_text(t.into());
            }
            ui.set_import_message("".into());
            ui.set_import_busy(false);
            ui.set_show_import(true);
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_close_import(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if !ui.get_import_busy() {
                    ui.set_show_import(false);
                    ui.set_import_message("".into());
                    ui.set_import_busy(false);
                }
            }
        });
    }

    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_submit_import(move |text: SharedString| {
            let t = text.trim().to_string();
            let Some(ui) = ui_weak.upgrade() else { return };
            if t.is_empty() {
                ui.set_import_message("Вставьте ссылку или URL подписки".into());
                return;
            }
            state.borrow_mut().last_clipboard = t.clone();
            ui.set_import_busy(true);
            ui.set_import_message("Загрузка…".into());
            let _ = tx.send(WorkerMsg::Ui(UiCmd::Import {
                text: t,
                auto: false,
            }));
        });
    }

    {
        let tx = cmd_tx.clone();
        ui.on_select_server(move |id: SharedString| {
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SelectServer(id.to_string())));
        });
    }
    {
        let tx = cmd_tx.clone();
        ui.on_remove_server(move |id: SharedString| {
            let _ = tx.send(WorkerMsg::Ui(UiCmd::RemoveServer(id.to_string())));
        });
    }
    {
        let tx = cmd_tx.clone();
        ui.on_refresh_all(move || {
            let _ = tx.send(WorkerMsg::Ui(UiCmd::RefreshAll));
        });
    }
    {
        let tx = cmd_tx.clone();
        ui.on_refresh_sub(move |id: SharedString| {
            let _ = tx.send(WorkerMsg::Ui(UiCmd::RefreshSub(id.to_string())));
        });
    }
    {
        let tx = cmd_tx.clone();
        ui.on_remove_sub(move |id: SharedString| {
            let _ = tx.send(WorkerMsg::Ui(UiCmd::RemoveSub(id.to_string())));
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_set_tab(move |i: i32| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_tab(i);
            }
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_auto_clipboard(move |v: bool| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_auto_clipboard(v);
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SetAutoClipboard(v)));
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_auto_connect(move |v: bool| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_auto_connect(v);
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SetAutoConnect(v)));
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_bypass_ru(move |v: bool| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_bypass_ru(v);
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SetBypassRu(v)));
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_system_proxy(move |v: bool| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_system_proxy(v);
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SetSystemProxy(v)));
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_tun(move |v: bool| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_tun_mode(v);
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::SetTun(v)));
        });
    }
    {
        let tx = cmd_tx.clone();
        let ui_weak = ui.as_weak();
        ui.on_dismiss_messages(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_error_text("".into());
                ui.set_notice_text("".into());
            }
            let _ = tx.send(WorkerMsg::Ui(UiCmd::ClearMessages));
        });
    }

    let timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let servers_model = servers_model.clone();
        let subs_model = subs_model.clone();
        let tx = cmd_tx.clone();
        let mut last_clip_poll = Instant::now() - Duration::from_secs(5);
        let mut last_uptime_update = Instant::now();
        let mut clipboard_init_tries = 0u32;
        timer.start(TimerMode::Repeated, Duration::from_millis(80), move || {
            let Some(ui) = ui_weak.upgrade() else { return };

            // События от воркера
            for ev in ev_rx.try_iter() {
                match ev {
                    WorkerEvent::Snapshot(snap) => {
                        let mut st = state.borrow_mut();
                        apply_snapshot(&ui, &mut st, snap, &servers_model, &subs_model);
                    }
                    WorkerEvent::Ping { id, ms } => {
                        let mut st = state.borrow_mut();
                        let ping_text = ms.map(|v| format!("{v} мс")).unwrap_or_else(|| "—".into());
                        if let Some(idx) = st
                            .server_rows
                            .iter()
                            .position(|r| !r.is_group && r.id.as_str() == id.as_str())
                        {
                            st.server_rows[idx].ping = ping_text.clone().into();
                            servers_model.set_row_data(idx, st.server_rows[idx].clone());
                        }
                        if st.selected_id == id {
                            ui.set_selected_ping(
                                ms.map(|v| format!("{v} мс")).unwrap_or_default().into(),
                            );
                        }
                    }
                    WorkerEvent::ImportDone { auto, result } => {
                        if !auto {
                            ui.set_import_busy(false);
                            match result {
                                Ok(_) => {
                                    ui.set_show_import(false);
                                    ui.set_import_text("".into());
                                    ui.set_import_message("".into());
                                    ui.set_tab(1);
                                }
                                Err(e) => {
                                    ui.set_import_message(e.into());
                                }
                            }
                        }
                    }
                }
            }

            // Автоимпорт из буфера обмена
            if last_clip_poll.elapsed() >= Duration::from_millis(650) {
                last_clip_poll = Instant::now();
                let mut st = state.borrow_mut();
                if st.clipboard.is_none() && clipboard_init_tries < 50 {
                    clipboard_init_tries += 1;
                    st.clipboard = arboard::Clipboard::new().ok();
                }
                let auto_enabled = ui.get_auto_clipboard();
                let sheet_open = ui.get_show_import();
                if auto_enabled && !sheet_open {
                    if let Some(cb) = st.clipboard.as_mut() {
                        match cb.get_text() {
                            Ok(text) => {
                                let t = text.trim().to_string();
                                if t != st.last_clipboard {
                                    st.last_clipboard = t.clone();
                                    if clipboard_should_auto(&t) {
                                        ui.set_notice_text(
                                            "Найдена ссылка в буфере — импортирую…".into(),
                                        );
                                        let _ = tx.send(WorkerMsg::Ui(UiCmd::Import {
                                            text: t,
                                            auto: true,
                                        }));
                                    }
                                }
                                st.clipboard_checked = true;
                            }
                            Err(arboard::Error::ContentNotAvailable) => {
                                st.clipboard_checked = true;
                            }
                            Err(_) => {
                                st.clipboard = None;
                            }
                        }
                    }
                } else if !auto_enabled && !sheet_open {
                    if let Some(cb) = st.clipboard.as_mut() {
                        if let Ok(text) = cb.get_text() {
                            st.last_clipboard = text.trim().to_string();
                        }
                    }
                }
            }

            // Обновление таймера подключения
            if last_uptime_update.elapsed() >= Duration::from_secs(1) {
                last_uptime_update = Instant::now();
                let st = state.borrow();
                if st.connected && !st.busy {
                    if let Some(t) = st.connected_at {
                        let elapsed = now_unix() - t;
                        ui.set_status_sub(
                            format!("Подключено · {}", format_uptime(elapsed)).into(),
                        );
                    }
                }
            }
        });
    }

    ui.run().unwrap();
    drop(timer);
    drop(cmd_tx);
}
