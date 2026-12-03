use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

pub const API_PORT: u16 = 10085;
pub const THEMES: [&str; 8] = [
    "classic",
    "autumn",
    "winter",
    "newyear",
    "halloween",
    "spring",
    "summer",
    "valentine",
];
pub const ACCENTS: [&str; 6] = ["violet", "cyan", "green", "orange", "pink", "gold"];

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub core_path: String,
    pub socks_port: u16,
    pub http_port: u16,
    pub system_proxy: bool,
    pub bypass_local: bool,
    pub auto_connect: bool,
    pub launch_at_login: bool,
    pub close_to_tray: bool,
    pub accent: String,
    pub theme: String,
    pub theme_fx: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            core_path: String::new(),
            socks_port: 10808,
            http_port: 10809,
            system_proxy: true,
            bypass_local: true,
            auto_connect: false,
            launch_at_login: false,
            close_to_tray: false,
            accent: "violet".into(),
            theme: "classic".into(),
            theme_fx: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Params {
    pub server: String,
    pub port: u16,
    pub net: String,
    pub security: String,
    pub sni: String,
    pub host: String,
    pub path: String,
    pub flow: String,
    pub fp: String,
    pub pbk: String,
    pub sid: String,
    pub spx: String,
    pub alpn: String,
    pub header_type: String,
    pub seed: String,
    pub quic_security: String,
    pub quic_key: String,
    pub insecure: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Vless {
    pub id: String,
    pub flow: String,
    pub params: Params,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Vmess {
    pub id: String,
    pub alter_id: u16,
    pub cipher: String,
    pub params: Params,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Trojan {
    pub password: String,
    pub params: Params,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shadowsocks {
    pub method: String,
    pub password: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Auth {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub link: String,
    pub added_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vless: Option<Vless>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vmess: Option<Vmess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trojan: Option<Trojan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ss: Option<Shadowsocks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Auth>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    pub added_at: i64,
    pub updated_at: i64,
    pub count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Data {
    pub settings: Settings,
    pub profiles: Vec<Profile>,
    pub subscriptions: Vec<Subscription>,
    pub active_id: Option<String>,
}

impl Default for Data {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            profiles: Vec::new(),
            subscriptions: Vec::new(),
            active_id: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LogLine {
    pub t: i64,
    pub level: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Traffic {
    pub up: u64,
    pub down: u64,
}

#[derive(Default)]
pub struct Runtime {
    pub status: String,
    pub since: Option<i64>,
    pub error: String,
    pub proxy_on: bool,
    pub child: Option<Child>,
    pub pid: Option<u32>,
    pub killing: bool,
    pub logs: Vec<LogLine>,
    pub traffic: Traffic,
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            status: "stopped".into(),
            ..Default::default()
        }
    }

    pub fn log(&mut self, level: &str, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.logs.push(LogLine {
            t: now_ms(),
            level: level.into(),
            text,
        });
        while self.logs.len() > 600 {
            self.logs.remove(0);
        }
    }
}

pub struct Shared {
    pub data: Mutex<Data>,
    pub rt: Mutex<Runtime>,
    pub quitting: AtomicBool,
    pub stats_gen: AtomicU64,
    pub downloading: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            data: Mutex::new(Data::default()),
            rt: Mutex::new(Runtime::new()),
            quitting: AtomicBool::new(false),
            stats_gen: AtomicU64::new(0),
            downloading: AtomicBool::new(false),
        }
    }

    pub fn load(&self) {
        let mut data = self.data.lock().unwrap();
        if let Ok(text) = std::fs::read_to_string(data_file()) {
            if let Ok(loaded) = serde_json::from_str::<Data>(&text) {
                *data = loaded;
            }
        }
        if let Some(active) = data.active_id.clone() {
            if !data.profiles.iter().any(|p| p.id == active) {
                data.active_id = data.profiles.first().map(|p| p.id.clone());
            }
        }
    }
}

pub fn save_data(data: &Data) -> Result<(), String> {
    let dir = user_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("apfk.json.tmp");
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, data_file()).map_err(|e| e.to_string())
}

pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn user_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(app_dir)
        .join("APFK")
}

pub fn local_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(user_dir)
        .join("APFK")
}

pub fn data_file() -> PathBuf {
    user_dir().join("apfk.json")
}

pub fn core_dir() -> PathBuf {
    user_dir().join("core")
}

pub fn runtime_dir() -> PathBuf {
    user_dir().join("runtime")
}

pub fn config_file() -> PathBuf {
    runtime_dir().join("config.json")
}

pub fn proxy_backup_file() -> PathBuf {
    local_dir().join("proxy-backup.json")
}

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn resource_core(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .resource_dir()
        .ok()
        .map(|p| p.join("core").join("xray.exe"))
}

pub fn resolve_core_path(app: &AppHandle, settings: &Settings) -> Option<PathBuf> {
    let mut list: Vec<PathBuf> = Vec::new();
    if !settings.core_path.is_empty() {
        list.push(PathBuf::from(&settings.core_path));
    }
    list.push(app_dir().join("core").join("xray.exe"));
    list.push(core_dir().join("xray.exe"));
    if let Some(p) = resource_core(app) {
        list.push(p);
    }
    list.into_iter().find(|p| p.is_file())
}

pub fn core_info(app: &AppHandle, settings: &Settings) -> Value {
    match resolve_core_path(app, settings) {
        Some(p) => json!({ "present": true, "path": p.to_string_lossy() }),
        None => json!({ "present": false, "path": "" }),
    }
}

pub fn build_state(app: &AppHandle, shared: &Shared) -> Value {
    let data = shared.data.lock().unwrap();
    let rt = shared.rt.lock().unwrap();
    json!({
        "version": version(),
        "settings": &data.settings,
        "profiles": &data.profiles,
        "subscriptions": &data.subscriptions,
        "activeId": &data.active_id,
        "status": &rt.status,
        "since": rt.since,
        "error": &rt.error,
        "proxyOn": rt.proxy_on,
        "core": core_info(app, &data.settings),
        "apiPort": API_PORT
    })
}

pub fn emit_state(app: &AppHandle, shared: &Shared) {
    let state = build_state(app, shared);
    let label = match state
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("stopped")
    {
        "running" => "Подключено",
        "starting" => "Подключение…",
        "stopping" => "Отключение…",
        _ => "Отключено",
    };
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("APFK — {}", label)));
    }
    let _ = app.emit("state:changed", state);
}

pub fn log_line(app: &AppHandle, shared: &Shared, level: &str, text: impl Into<String>) {
    let line = {
        let mut rt = shared.rt.lock().unwrap();
        let before = rt.logs.len();
        rt.log(level, text);
        if rt.logs.len() == before {
            return;
        }
        rt.logs.last().cloned().unwrap()
    };
    let _ = app.emit("xray:log", line);
}
