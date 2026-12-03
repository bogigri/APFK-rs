use crate::state::{
    self, build_state, emit_state, log_line, now_ms, resolve_core_path, Data, Profile, Settings,
    Shared, Subscription, ACCENTS, THEMES,
};
use crate::{proxy, uri, xray};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

fn arg(payload: &Option<Value>, key: &str) -> String {
    payload
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn add_parsed(data: &mut Data, list: Vec<Profile>, sub_id: &str) -> u32 {
    let mut existing: std::collections::HashSet<String> =
        data.profiles.iter().map(|p| p.link.clone()).collect();
    let mut added = 0;
    for mut p in list {
        if existing.contains(&p.link) {
            continue;
        }
        existing.insert(p.link.clone());
        if !sub_id.is_empty() {
            p.sub_id = Some(sub_id.to_string());
        }
        data.profiles.push(p);
        added += 1;
    }
    if data.active_id.is_none() {
        data.active_id = data.profiles.first().map(|p| p.id.clone());
    }
    added
}

fn clamp_port(value: u16, fallback: u16) -> u16 {
    if value == 0 {
        fallback
    } else {
        value
    }
}

pub fn apply_login_item(enabled: bool) {
    let result = (|| -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .map_err(|e| e.to_string())?;
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            key.set_value("APFK", &format!("\"{}\"", exe.display()))
                .map_err(|e| e.to_string())?;
        } else {
            let _ = key.delete_value("APFK");
        }
        Ok(())
    })();
    let _ = result;
}

async fn fetch_subscription(url: &str) -> Result<Vec<Profile>, String> {
    if !(url.to_ascii_lowercase().starts_with("http://")
        || url.to_ascii_lowercase().starts_with("https://"))
    {
        return Err("Ссылка подписки должна начинаться с http:// или https://".into());
    }
    let client = reqwest::Client::builder()
        .user_agent("APFK/1.0 (Xray client; Windows)")
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .header("Accept", "*/*")
        .timeout(Duration::from_secs(25))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "Сервер подписки ответил {}",
            response.status().as_u16()
        ));
    }
    let text = response.text().await.map_err(|e| e.to_string())?;
    let parsed = uri::parse_subscription_text(&text);
    if parsed.is_empty() {
        return Err("В подписке не найдено поддерживаемых ссылок".into());
    }
    Ok(parsed)
}

fn mask_user_path(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        if let Some(idx) = rest.find("C:\\Users\\") {
            out.push_str(&rest[..idx]);
            out.push_str("C:\\Users\\<user>");
            let after = &rest[idx + 9..];
            if let Some(slash) = after.find('\\') {
                rest = &after[slash..];
            } else {
                break;
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

fn sanitize_log_line(line: &str, hosts: &[String]) -> String {
    if line.trim_start().starts_with("Сервер:") {
        return "Сервер: <скрыт>".to_string();
    }
    let mut out = line.to_string();
    for host in hosts {
        if host.len() > 3 {
            out = out.replace(host, "<server>");
        }
    }
    mask_user_path(&out)
}

fn issue_url(title: &str, body: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("title", title)
        .append_pair("body", body)
        .append_pair(
            "labels",
            if title.starts_with("Улучшение") {
                "enhancement"
            } else {
                "bug"
            },
        );
    format!(
        "https://github.com/bogigri/APFK-rs/issues/new?{}",
        query.finish()
    )
}

fn build_support(
    app: &AppHandle,
    shared: &Arc<Shared>,
    kind: &str,
) -> Result<(String, String), String> {
    let (settings, profile_count, sub_count, status, error, proxy_on, logs) = {
        let data = shared.data.lock().unwrap();
        let rt = shared.rt.lock().unwrap();
        (
            data.settings.clone(),
            data.profiles.len(),
            data.subscriptions.len(),
            rt.status.clone(),
            rt.error.clone(),
            rt.proxy_on,
            rt.logs.clone(),
        )
    };
    let hosts: Vec<String> = {
        let data = shared.data.lock().unwrap();
        data.profiles.iter().map(|p| p.host.clone()).collect()
    };
    let core = resolve_core_path(app, &settings)
        .map(|p| mask_user_path(&p.to_string_lossy()))
        .unwrap_or_else(|| "не найдено".to_string());
    let arch = std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_else(|_| "x64".into());
    let mut log_text = String::new();
    for line in logs.iter().rev().take(200).rev() {
        log_text.push_str(&sanitize_log_line(&line.text, &hosts));
        log_text.push('\n');
    }
    log_text = log_text.trim_end().to_string();

    let intro = if kind == "feature" {
        "### Что улучшить\n\n<!-- Опишите идею и зачем она нужна. -->"
    } else {
        "### Что случилось\n\n<!-- Опишите: что нажимали, что ожидали и что произошло. -->"
    };
    let header = format!(
        "{}\n\n### Диагностика\n- Версия: {}\n- ОС: {} ({})\n- Статус: {}\n- Ошибка: {}\n- Системный прокси: {}\n- Ядро Xray: {}\n- Порты: SOCKS {} ({}), HTTP {} ({}), API {} ({})\n- Профилей: {}, подписок: {}\n",
        intro,
        state::version(),
        std::env::consts::OS,
        arch,
        status,
        if error.is_empty() { "нет" } else { error.as_str() },
        if proxy_on { "включён" } else { "выключен" },
        core,
        settings.socks_port,
        if xray::port_free(settings.socks_port) { "свободен" } else { "занят" },
        settings.http_port,
        if xray::port_free(settings.http_port) { "свободен" } else { "занят" },
        state::API_PORT,
        if xray::port_free(state::API_PORT) { "свободен" } else { "занят" },
        profile_count,
        sub_count
    );
    let report = if kind == "feature" || log_text.is_empty() {
        header.clone()
    } else {
        format!("{header}\n### Лог\n```\n{log_text}\n```\n")
    };

    let title = if kind == "feature" {
        format!("Улучшение: APFK {}", state::version())
    } else {
        format!("Не работает: APFK {}", state::version())
    };

    let lines: Vec<&str> = if kind == "feature" {
        Vec::new()
    } else {
        log_text.lines().collect()
    };
    let mut keep = lines.len();
    loop {
        let selected = if keep == 0 {
            String::new()
        } else {
            lines[lines.len() - keep..].join("\n")
        };
        let body = if kind == "feature" || selected.is_empty() {
            header.clone()
        } else {
            format!("{header}\n### Лог (последние {keep} строк)\n```\n{selected}\n```\n")
        };
        let encoded = issue_url(&title, &body);
        if encoded.len() <= 7500 || keep == 0 {
            return Ok((encoded, report));
        }
        keep = keep.saturating_sub(10);
    }
}

#[tauri::command]
pub async fn api(
    app: AppHandle,
    shared: State<'_, Arc<Shared>>,
    channel: String,
    payload: Option<Value>,
) -> Result<Value, String> {
    let shared = shared.inner().clone();
    match channel.as_str() {
        "state:get" => Ok(build_state(&app, &shared)),

        "profile:add" => {
            let link = arg(&payload, "link");
            let name = arg(&payload, "name");
            let mut parsed = uri::parse_uri(&link)?
                .ok_or("Не удалось разобрать ссылку. Поддерживаются vless, vmess, trojan, ss, socks, http.")?;
            if !name.trim().is_empty() {
                parsed.name = name.trim().to_string();
            }
            let mut data = shared.data.lock().unwrap();
            if add_parsed(&mut data, vec![parsed.clone()], "") == 0 {
                return Err("Этот сервер уже добавлен".into());
            }
            state::save_data(&data)?;
            let out = serde_json::to_value(parsed).map_err(|e| e.to_string())?;
            drop(data);
            emit_state(&app, &shared);
            Ok(out)
        }

        "profile:add-batch" => {
            let text = arg(&payload, "text");
            let list = uri::parse_subscription_text(&text);
            if list.is_empty() {
                return Err("Не найдено поддерживаемых ссылок".into());
            }
            let total = list.len();
            let mut data = shared.data.lock().unwrap();
            let added = add_parsed(&mut data, list, "");
            state::save_data(&data)?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!({ "added": added, "total": total }))
        }

        "profile:delete" => {
            let id = arg(&payload, "id");
            let empty = {
                let mut data = shared.data.lock().unwrap();
                data.profiles.retain(|p| p.id != id);
                if data.active_id.as_deref() == Some(id.as_str()) {
                    data.active_id = data.profiles.first().map(|p| p.id.clone());
                }
                let empty = data.profiles.is_empty();
                state::save_data(&data)?;
                empty
            };
            if empty {
                xray::stop(&app, &shared).await.ok();
            }
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "profile:set-active" => {
            let id = arg(&payload, "id");
            let mut data = shared.data.lock().unwrap();
            if !data.profiles.iter().any(|p| p.id == id) {
                return Err("Профиль не найден".into());
            }
            data.active_id = Some(id);
            state::save_data(&data)?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "profile:rename" => {
            let id = arg(&payload, "id");
            let name = arg(&payload, "name");
            let clean = name.trim();
            if clean.is_empty() {
                return Err("Имя не может быть пустым".into());
            }
            let mut data = shared.data.lock().unwrap();
            let profile = data
                .profiles
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or("Профиль не найден")?;
            profile.name = clean.chars().take(80).collect();
            state::save_data(&data)?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "profile:ping" => {
            let id = arg(&payload, "id");
            let profile = {
                let data = shared.data.lock().unwrap();
                data.profiles.iter().find(|p| p.id == id).cloned()
            }
            .ok_or("Профиль не найден")?;
            let ms = xray::tcp_ping(&profile.host, profile.port, 3500).await;
            Ok(match ms {
                Some(v) => json!(v),
                None => Value::Null,
            })
        }

        "profiles:ping-all" => {
            let profiles = {
                let data = shared.data.lock().unwrap();
                data.profiles.clone()
            };
            Ok(Value::Object(xray::ping_all(profiles).await))
        }

        "sub:add" => {
            let url = arg(&payload, "url").trim().to_string();
            if url.is_empty() {
                return Err("Укажите ссылку подписки".into());
            }
            let fallback_name = {
                let parsed = url::Url::parse(&url).map_err(|_| "Некорректная ссылка подписки")?;
                parsed.host_str().unwrap_or("Подписка").to_string()
            };
            let parsed = fetch_subscription(&url).await?;
            let id = uri::uid();
            let now = now_ms();
            let sub = Subscription {
                id: id.clone(),
                name: {
                    let custom = arg(&payload, "name").trim().to_string();
                    if custom.is_empty() {
                        fallback_name
                    } else {
                        custom
                    }
                },
                url: url.clone(),
                added_at: now,
                updated_at: now,
                count: parsed.len() as u32,
            };
            let total = parsed.len();
            let mut data = shared.data.lock().unwrap();
            let added = add_parsed(&mut data, parsed, &id);
            data.subscriptions.push(sub.clone());
            state::save_data(&data)?;
            let sub_value = serde_json::to_value(&sub).map_err(|e| e.to_string())?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!({ "added": added, "total": total, "sub": sub_value }))
        }

        "sub:refresh" => {
            let id = arg(&payload, "id");
            let (sub, previous_link) = {
                let data = shared.data.lock().unwrap();
                let sub = data
                    .subscriptions
                    .iter()
                    .find(|s| s.id == id)
                    .cloned()
                    .ok_or("Подписка не найдена")?;
                let previous_link = data
                    .active_id
                    .as_ref()
                    .and_then(|a| data.profiles.iter().find(|p| &p.id == a))
                    .map(|p| p.link.clone())
                    .unwrap_or_default();
                (sub, previous_link)
            };
            let parsed = fetch_subscription(&sub.url).await?;
            let total = parsed.len() as u32;
            let mut data = shared.data.lock().unwrap();
            data.profiles
                .retain(|p| p.sub_id.as_deref() != Some(id.as_str()));
            let added = add_parsed(&mut data, parsed, &id);
            if !previous_link.is_empty() {
                let found_id = data
                    .profiles
                    .iter()
                    .find(|p| p.link == previous_link && p.sub_id.as_deref() == Some(id.as_str()))
                    .map(|p| p.id.clone());
                if let Some(found_id) = found_id {
                    data.active_id = Some(found_id);
                }
            }
            if let Some(active) = data.active_id.clone() {
                if !data.profiles.iter().any(|p| p.id == active) {
                    data.active_id = data.profiles.first().map(|p| p.id.clone());
                }
            }
            if let Some(existing) = data.subscriptions.iter_mut().find(|s| s.id == id) {
                existing.updated_at = now_ms();
                existing.count = total;
            }
            state::save_data(&data)?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!({ "added": added }))
        }

        "sub:delete" => {
            let id = arg(&payload, "id");
            let mut data = shared.data.lock().unwrap();
            data.subscriptions.retain(|s| s.id != id);
            let active_removed = data
                .active_id
                .as_ref()
                .map(|a| {
                    data.profiles
                        .iter()
                        .any(|p| &p.id == a && p.sub_id.as_deref() == Some(id.as_str()))
                })
                .unwrap_or(false);
            data.profiles
                .retain(|p| p.sub_id.as_deref() != Some(id.as_str()));
            if active_removed {
                data.active_id = data.profiles.first().map(|p| p.id.clone());
            }
            state::save_data(&data)?;
            drop(data);
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "xray:start" => xray::start(&app, &shared).await,
        "xray:stop" => xray::stop(&app, &shared).await,
        "xray:logs" => {
            let rt = shared.rt.lock().unwrap();
            let start = rt.logs.len().saturating_sub(300);
            Ok(serde_json::to_value(&rt.logs[start..]).map_err(|e| e.to_string())?)
        }
        "xray:clear-logs" => {
            shared.rt.lock().unwrap().logs.clear();
            Ok(json!(true))
        }
        "xray:probe" => {
            let running = {
                let rt = shared.rt.lock().unwrap();
                rt.status == "running"
            };
            if !running {
                return Err("Сначала подключитесь".into());
            }
            let port = {
                let data = shared.data.lock().unwrap();
                data.settings.socks_port
            };
            let ms = xray::socks_probe(port).await;
            Ok(match ms {
                Some(v) => json!(v),
                None => Value::Null,
            })
        }

        "proxy:enable" => {
            let (http_port, bypass) = {
                let data = shared.data.lock().unwrap();
                (data.settings.http_port, data.settings.bypass_local)
            };
            proxy::enable(http_port, bypass)?;
            {
                let mut rt = shared.rt.lock().unwrap();
                rt.proxy_on = true;
            }
            log_line(
                &app,
                &shared,
                "app",
                format!("Системный прокси включён: 127.0.0.1:{}", http_port),
            );
            emit_state(&app, &shared);
            Ok(json!(true))
        }
        "proxy:disable" => {
            proxy::disable()?;
            {
                let mut rt = shared.rt.lock().unwrap();
                rt.proxy_on = false;
            }
            log_line(&app, &shared, "app", "Системный прокси выключен");
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "settings:save" => {
            let prev = {
                let data = shared.data.lock().unwrap();
                data.settings.clone()
            };
            let mut current = serde_json::to_value(&prev).map_err(|e| e.to_string())?;
            if let Some(patch) = payload.as_ref().and_then(|p| p.as_object()) {
                for (k, v) in patch {
                    current[k.as_str()] = v.clone();
                }
            }
            let mut next: Settings = serde_json::from_value(current).map_err(|e| e.to_string())?;
            next.socks_port = clamp_port(next.socks_port, 10808);
            next.http_port = clamp_port(next.http_port, 10809);
            if !THEMES.contains(&next.theme.as_str()) {
                next.theme = if THEMES.contains(&prev.theme.as_str()) {
                    prev.theme.clone()
                } else {
                    "classic".into()
                };
            }
            if !ACCENTS.contains(&next.accent.as_str()) {
                next.accent = if ACCENTS.contains(&prev.accent.as_str()) {
                    prev.accent.clone()
                } else {
                    "violet".into()
                };
            }
            if next.socks_port == next.http_port {
                return Err("Порты SOCKS и HTTP должны различаться".into());
            }

            {
                let mut data = shared.data.lock().unwrap();
                data.settings = next.clone();
                state::save_data(&data)?;
            }
            apply_login_item(next.launch_at_login);

            let running = {
                let rt = shared.rt.lock().unwrap();
                rt.status == "running"
            };
            if running && next.system_proxy && !prev.system_proxy {
                if let Err(err) = proxy::enable(next.http_port, next.bypass_local) {
                    let mut data = shared.data.lock().unwrap();
                    data.settings = prev;
                    let _ = state::save_data(&data);
                    drop(data);
                    emit_state(&app, &shared);
                    log_line(&app, &shared, "err", format!("Системный прокси: {}", err));
                    return Err(err);
                }
                let mut rt = shared.rt.lock().unwrap();
                rt.proxy_on = true;
            } else if running && !next.system_proxy && prev.system_proxy {
                if let Err(err) = proxy::disable() {
                    let mut data = shared.data.lock().unwrap();
                    data.settings = prev;
                    let _ = state::save_data(&data);
                    drop(data);
                    emit_state(&app, &shared);
                    log_line(
                        &app,
                        &shared,
                        "err",
                        format!("Сброс системного прокси: {}", err),
                    );
                    return Err(err);
                }
                let mut rt = shared.rt.lock().unwrap();
                rt.proxy_on = false;
            }

            emit_state(&app, &shared);
            Ok(serde_json::to_value(&next).map_err(|e| e.to_string())?)
        }

        "core:download" => xray::download_core(&app, &shared).await,

        "core:locate" => {
            let picked = tauri::async_runtime::spawn_blocking(|| {
                rfd::FileDialog::new()
                    .set_title("Укажите xray.exe")
                    .add_filter("Xray core", &["exe"])
                    .pick_file()
            })
            .await
            .map_err(|e| e.to_string())?;
            let path = match picked {
                Some(p) => p,
                None => return Ok(json!({ "canceled": true })),
            };
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if name != "xray.exe" {
                return Err("Выберите именно xray.exe".into());
            }
            {
                let mut data = shared.data.lock().unwrap();
                data.settings.core_path = path.to_string_lossy().to_string();
                state::save_data(&data)?;
            }
            emit_state(&app, &shared);
            Ok(json!({ "path": path.to_string_lossy() }))
        }

        "core:clear-path" => {
            {
                let mut data = shared.data.lock().unwrap();
                data.settings.core_path.clear();
                state::save_data(&data)?;
            }
            emit_state(&app, &shared);
            Ok(json!(true))
        }

        "clipboard:read" => {
            let text = tauri::async_runtime::spawn_blocking(|| {
                arboard::Clipboard::new()
                    .ok()
                    .and_then(|mut c| c.get_text().ok())
                    .unwrap_or_default()
            })
            .await
            .map_err(|e| e.to_string())?;
            Ok(json!(text))
        }
        "clipboard:write" => {
            let text = match payload.as_ref() {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v
                    .get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string(),
                None => String::new(),
            };
            tauri::async_runtime::spawn_blocking(move || {
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(text);
                }
            })
            .await
            .map_err(|e| e.to_string())?;
            Ok(json!(true))
        }

        "app:open-external" => {
            let url = match payload.as_ref().and_then(|v| v.as_str()) {
                Some(u) => u.to_string(),
                None => arg(&payload, "url"),
            };
            if !url.to_ascii_lowercase().starts_with("https://") {
                return Err("Разрешены только https-ссылки".into());
            }
            open::that(url).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }

        "window:minimize" => {
            if let Some(w) = app.get_webview_window("main") {
                w.minimize().map_err(|e| e.to_string())?;
            }
            Ok(json!(true))
        }
        "window:maximize" => {
            if let Some(w) = app.get_webview_window("main") {
                if w.is_maximized().unwrap_or(false) {
                    w.unmaximize().map_err(|e| e.to_string())?;
                } else {
                    w.maximize().map_err(|e| e.to_string())?;
                }
            }
            Ok(json!(true))
        }
        "window:close" => {
            if let Some(w) = app.get_webview_window("main") {
                w.close().map_err(|e| e.to_string())?;
            }
            Ok(json!(true))
        }
        "window:state" => {
            let maximized = app
                .get_webview_window("main")
                .and_then(|w| w.is_maximized().ok())
                .unwrap_or(false);
            Ok(json!({ "maximized": maximized }))
        }

        "app:quit" => {
            shared.quitting.store(true, Ordering::SeqCst);
            xray::shutdown(&shared);
            app.exit(0);
            Ok(json!(true))
        }

        "app:autoconnect" => {
            let (auto, active, has_core) = {
                let data = shared.data.lock().unwrap();
                (
                    data.settings.auto_connect,
                    data.active_id.is_some(),
                    resolve_core_path(&app, &data.settings).is_some(),
                )
            };
            if !auto || !active || !has_core {
                return Ok(json!(false));
            }
            xray::start(&app, &shared).await?;
            Ok(json!(true))
        }

        "support:report" => {
            let kind = arg(&payload, "kind");
            let kind = if kind == "feature" { "feature" } else { "bug" };
            let (url, report) = build_support(&app, &shared, kind)?;
            Ok(json!({ "url": url, "report": report }))
        }

        other => Err(format!("Неизвестный канал: {}", other)),
    }
}
