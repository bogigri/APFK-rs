use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::Path;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

#[link(name = "wininet")]
extern "system" {
    fn InternetSetOptionW(
        hinternet: *mut c_void,
        dwoption: u32,
        lpbuffer: *mut c_void,
        dwbufferlength: u32,
    ) -> i32;
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Backup {
    proxy_enable: u32,
    proxy_server: String,
    proxy_override: String,
    #[serde(rename = "autoConfigURL", alias = "autoConfigUrl", default)]
    auto_config_url: String,
    saved_at: String,
}

fn open_key() -> Result<RegKey, String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(INTERNET_SETTINGS, KEY_READ | KEY_WRITE)
        .map_err(|e| e.to_string())
}

fn get_u32(key: &RegKey, name: &str) -> u32 {
    key.get_value::<u32, _>(name).unwrap_or(0)
}

fn get_string(key: &RegKey, name: &str) -> String {
    key.get_value::<String, _>(name).unwrap_or_default()
}

fn refresh() {
    // 39 = INTERNET_OPTION_SETTINGS_CHANGED, 37 = INTERNET_OPTION_REFRESH
    unsafe {
        InternetSetOptionW(std::ptr::null_mut(), 39, std::ptr::null_mut(), 0);
        InternetSetOptionW(std::ptr::null_mut(), 37, std::ptr::null_mut(), 0);
    }
}

fn backup_path() -> std::path::PathBuf {
    crate::state::proxy_backup_file()
}

pub fn enable(http_port: u16, bypass_local: bool) -> Result<(), String> {
    let key = open_key()?;
    let path = backup_path();
    if !path.is_file() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let backup = Backup {
            proxy_enable: get_u32(&key, "ProxyEnable"),
            proxy_server: get_string(&key, "ProxyServer"),
            proxy_override: get_string(&key, "ProxyOverride"),
            auto_config_url: get_string(&key, "AutoConfigURL"),
            saved_at: format!("{}", crate::state::now_ms()),
        };
        let text = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
    }

    key.set_value("ProxyEnable", &1u32)
        .map_err(|e| e.to_string())?;
    key.set_value("ProxyServer", &format!("127.0.0.1:{}", http_port))
        .map_err(|e| e.to_string())?;
    let overrides = if bypass_local {
        "<local>;localhost;127.*;10.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;192.168.*"
    } else {
        "localhost"
    };
    key.set_value("ProxyOverride", &overrides.to_string())
        .map_err(|e| e.to_string())?;
    let _ = key.delete_value("AutoConfigURL");
    refresh();
    Ok(())
}

pub fn disable() -> Result<(), String> {
    let path = backup_path();
    let key = open_key()?;
    if path.is_file() {
        let result = (|| -> Result<(), String> {
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            match serde_json::from_str::<Backup>(&text) {
                Ok(backup) => {
                    key.set_value("ProxyEnable", &backup.proxy_enable)
                        .map_err(|e| e.to_string())?;
                    if backup.proxy_server.is_empty() {
                        let _ = key.delete_value("ProxyServer");
                    } else {
                        key.set_value("ProxyServer", &backup.proxy_server)
                            .map_err(|e| e.to_string())?;
                    }
                    if backup.proxy_override.is_empty() {
                        let _ = key.delete_value("ProxyOverride");
                    } else {
                        key.set_value("ProxyOverride", &backup.proxy_override)
                            .map_err(|e| e.to_string())?;
                    }
                    if backup.auto_config_url.is_empty() {
                        let _ = key.delete_value("AutoConfigURL");
                    } else {
                        key.set_value("AutoConfigURL", &backup.auto_config_url)
                            .map_err(|e| e.to_string())?;
                    }
                }
                Err(_) => {
                    key.set_value("ProxyEnable", &0u32)
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_file(Path::new(&path));
        refresh();
        result?;
    } else {
        key.set_value("ProxyEnable", &0u32)
            .map_err(|e| e.to_string())?;
        refresh();
    }
    Ok(())
}
