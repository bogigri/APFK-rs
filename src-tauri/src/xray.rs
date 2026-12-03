use crate::state::{
    self, build_state, config_file, core_dir, emit_state, log_line, now_ms, resolve_core_path,
    runtime_dir, user_dir, Profile, Settings, Shared,
};
use crate::uri;
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use wait_timeout::ChildExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn find_free(start: u16, avoid: &[u16]) -> Option<u16> {
    let end = start.saturating_add(100);
    (start..=end).find(|port| !avoid.contains(port) && port_free(*port))
}

fn ensure_free_ports(
    app: &AppHandle,
    shared: &Arc<Shared>,
    mut settings: Settings,
) -> Result<Settings, String> {
    let mut changed = false;
    if !port_free(settings.socks_port) {
        let next = find_free(settings.socks_port.saturating_add(1), &[settings.http_port])
            .ok_or("Не найден свободный SOCKS-порт")?;
        log_line(
            app,
            shared,
            "app",
            format!(
                "Порт SOCKS {} занят — использую {}",
                settings.socks_port, next
            ),
        );
        settings.socks_port = next;
        changed = true;
    }
    if !port_free(settings.http_port) {
        let next = find_free(settings.http_port.saturating_add(1), &[settings.socks_port])
            .ok_or("Не найден свободный HTTP-порт")?;
        log_line(
            app,
            shared,
            "app",
            format!(
                "Порт HTTP {} занят — использую {}",
                settings.http_port, next
            ),
        );
        settings.http_port = next;
        changed = true;
    }
    if !port_free(state::API_PORT) {
        return Err(format!(
            "Порт {} занят другой программой. Закройте её или лишний xray.exe и повторите.",
            state::API_PORT
        ));
    }
    if changed {
        {
            let mut data = shared.data.lock().unwrap();
            data.settings.socks_port = settings.socks_port;
            data.settings.http_port = settings.http_port;
            state::save_data(&data)?;
        }
        emit_state(app, shared);
    }
    Ok(settings)
}

pub fn log(app: &AppHandle, shared: &Arc<Shared>, level: &str, text: impl Into<String>) {
    log_line(app, shared, level, text);
}

fn set_error_status(app: &AppHandle, shared: &Arc<Shared>, message: &str) {
    {
        let mut rt = shared.rt.lock().unwrap();
        rt.status = "stopped".into();
        rt.since = None;
        rt.error = message.to_string();
    }
    emit_state(app, shared);
}

pub async fn wait_port(port: u16, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn spawn_pipe_reader<R: std::io::Read + Send + 'static>(
    app: AppHandle,
    shared: Arc<Shared>,
    pipe: R,
    level: &'static str,
) {
    std::thread::spawn(move || {
        let reader = BufReader::new(pipe);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    let text = text.trim_end_matches('\r').to_string();
                    if !text.trim().is_empty() {
                        log_line(&app, &shared, level, text);
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn spawn_monitor(app: AppHandle, shared: Arc<Shared>, pid: u32) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(300));
        let exited = {
            let mut rt = shared.rt.lock().unwrap();
            if rt.pid != Some(pid) {
                return;
            }
            match rt.child.as_mut() {
                Some(child) => match child.try_wait() {
                    Ok(Some(status)) => {
                        rt.child = None;
                        rt.pid = None;
                        Some(status.code())
                    }
                    Ok(None) => None,
                    Err(_) => {
                        rt.child = None;
                        rt.pid = None;
                        Some(None)
                    }
                },
                None => None,
            }
        };
        if let Some(code) = exited {
            on_unexpected_exit(&app, &shared, code);
            return;
        }
    });
}

fn on_unexpected_exit(app: &AppHandle, shared: &Arc<Shared>, code: Option<i32>) {
    shared.stats_gen.fetch_add(1, Ordering::SeqCst);
    let was_killing = {
        let rt = shared.rt.lock().unwrap();
        rt.killing
    };
    if was_killing {
        let mut rt = shared.rt.lock().unwrap();
        rt.killing = false;
        return;
    }
    {
        let mut rt = shared.rt.lock().unwrap();
        if rt.proxy_on {
            let _ = crate::proxy::disable();
            rt.proxy_on = false;
        }
        rt.status = "stopped".into();
        rt.since = None;
        rt.traffic = Default::default();
        let text = match code {
            Some(c) => format!("Ядро завершилось с кодом {}", c),
            None => "Ядро завершилось".to_string(),
        };
        rt.error = text.clone();
        rt.log("err", format!("Ядро неожиданно завершилось ({})", text));
    }
    log(app, shared, "err", "Ядро неожиданно завершилось");
    let _ = app.emit("xray:traffic", json!({ "up": 0, "down": 0 }));
    emit_state(app, shared);
}

pub async fn start(app: &AppHandle, shared: &Arc<Shared>) -> Result<Value, String> {
    {
        let rt = shared.rt.lock().unwrap();
        if rt.status == "running" {
            drop(rt);
            return Ok(build_state(app, shared));
        }
        if rt.status == "starting" {
            return Err("Подключение уже идёт".into());
        }
    }

    let (profile, settings) = {
        let data = shared.data.lock().unwrap();
        let active = data.active_id.clone();
        let profile = data
            .profiles
            .iter()
            .find(|p| Some(p.id.clone()) == active)
            .cloned()
            .ok_or("Сначала выберите сервер")?;
        (profile, data.settings.clone())
    };
    let core = resolve_core_path(app, &settings)
        .ok_or("Ядро Xray не найдено. Откройте «Настройки» и скачайте ядро.")?;
    let settings = ensure_free_ports(app, shared, settings)?;

    {
        let mut rt = shared.rt.lock().unwrap();
        rt.status = "starting".into();
        rt.since = None;
        rt.error.clear();
        rt.killing = false;
    }
    emit_state(app, shared);

    let config = match uri::build_config(&settings, &profile) {
        Ok(c) => c,
        Err(err) => {
            set_error_status(app, shared, &err);
            return Err(err);
        }
    };
    if let Err(err) = std::fs::create_dir_all(runtime_dir())
        .and_then(|_| std::fs::write(config_file(), serde_json::to_string_pretty(&config)?))
    {
        let msg = format!("Не удалось записать конфиг: {}", err);
        set_error_status(app, shared, &msg);
        return Err(msg);
    }

    log(
        app,
        shared,
        "app",
        format!("Запуск ядра: {}", core.display()),
    );
    log(
        app,
        shared,
        "app",
        format!(
            "Сервер: {} ({}:{})",
            profile.name, profile.host, profile.port
        ),
    );

    let mut command = Command::new(&core);
    command
        .arg("-c")
        .arg(config_file())
        .current_dir(core.parent().unwrap_or(std::path::Path::new(".")))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(err) => {
            let msg = format!("Не удалось запустить ядро: {}", err);
            set_error_status(app, shared, &msg);
            return Err(msg);
        }
    };
    let pid = child.id();
    if let Some(stdout) = child.stdout.take() {
        spawn_pipe_reader(app.clone(), shared.clone(), stdout, "out");
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_pipe_reader(app.clone(), shared.clone(), stderr, "err");
    }
    {
        let mut rt = shared.rt.lock().unwrap();
        rt.child = Some(child);
        rt.pid = Some(pid);
    }
    spawn_monitor(app.clone(), shared.clone(), pid);

    let ready = wait_port(settings.socks_port, 10_000).await;
    let alive = {
        let rt = shared.rt.lock().unwrap();
        rt.pid == Some(pid)
    };
    if !ready || !alive {
        let previous_error = {
            let rt = shared.rt.lock().unwrap();
            rt.error.clone()
        };
        let _ = stop(app, shared).await;
        let msg = if previous_error.is_empty() {
            "Ядро Xray не запустилось. Проверьте лог.".to_string()
        } else {
            previous_error
        };
        set_error_status(app, shared, &msg);
        return Err(msg);
    }

    {
        let mut rt = shared.rt.lock().unwrap();
        rt.status = "running".into();
        rt.since = Some(now_ms());
        rt.error.clear();
        rt.traffic = Default::default();
    }
    emit_state(app, shared);
    start_stats(app.clone(), shared.clone());

    if settings.system_proxy {
        match crate::proxy::enable(settings.http_port, settings.bypass_local) {
            Ok(()) => {
                {
                    let mut rt = shared.rt.lock().unwrap();
                    rt.proxy_on = true;
                }
                log(
                    app,
                    shared,
                    "app",
                    format!("Системный прокси включён: 127.0.0.1:{}", settings.http_port),
                );
            }
            Err(err) => log(app, shared, "err", format!("Системный прокси: {}", err)),
        }
        emit_state(app, shared);
    }

    Ok(build_state(app, shared))
}

pub async fn stop(app: &AppHandle, shared: &Arc<Shared>) -> Result<Value, String> {
    shared.stats_gen.fetch_add(1, Ordering::SeqCst);
    let taken = {
        let mut rt = shared.rt.lock().unwrap();
        rt.killing = true;
        rt.pid = None;
        let child = rt.child.take();
        if child.is_some() {
            rt.status = "stopping".into();
        }
        child
    };
    if let Some(mut child) = taken {
        let pid = child.id();
        let _ = child.kill();
        match child.wait_timeout(Duration::from_secs(4)) {
            Ok(Some(_)) => {}
            _ => {
                let _ = Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        }
    }

    let proxy_on = {
        let rt = shared.rt.lock().unwrap();
        rt.proxy_on
    };
    if proxy_on {
        if let Err(err) = crate::proxy::disable() {
            log(
                app,
                shared,
                "err",
                format!("Сброс системного прокси: {}", err),
            );
        } else {
            log(app, shared, "app", "Системный прокси выключен");
        }
    }

    {
        let mut rt = shared.rt.lock().unwrap();
        rt.status = "stopped".into();
        rt.since = None;
        rt.child = None;
        rt.pid = None;
        rt.killing = false;
        rt.proxy_on = false;
        rt.traffic = Default::default();
    }
    let _ = app.emit("xray:traffic", json!({ "up": 0, "down": 0 }));
    emit_state(app, shared);
    Ok(build_state(app, shared))
}

fn start_stats(app: AppHandle, shared: Arc<Shared>) {
    let gen = shared.stats_gen.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            if shared.stats_gen.load(Ordering::SeqCst) != gen {
                return;
            }
            let running = {
                let rt = shared.rt.lock().unwrap();
                rt.status == "running"
            };
            if !running {
                continue;
            }
            if let Some((up, down)) = poll_stats(&app, &shared, gen).await {
                let changed = {
                    let mut rt = shared.rt.lock().unwrap();
                    if shared.stats_gen.load(Ordering::SeqCst) != gen {
                        return;
                    }
                    rt.traffic = crate::state::Traffic { up, down };
                    true
                };
                if changed {
                    let _ = app.emit("xray:traffic", json!({ "up": up, "down": down }));
                }
            }
        }
    });
}

async fn poll_stats(app: &AppHandle, shared: &Arc<Shared>, gen: u64) -> Option<(u64, u64)> {
    if shared.stats_gen.load(Ordering::SeqCst) != gen {
        return None;
    }
    let core = {
        let data = shared.data.lock().unwrap();
        resolve_core_path(app, &data.settings)?
    };
    let mut command = tokio::process::Command::new(core);
    command
        .args([
            "api",
            "statsquery",
            &format!("--server=127.0.0.1:{}", state::API_PORT),
            "-pattern",
            "inbound>>>",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let child = command.spawn().ok()?;
    let output = tokio::time::timeout(Duration::from_secs(4), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let parsed: Value = serde_json::from_slice(&output.stdout).ok()?;
    let mut up = 0u64;
    let mut down = 0u64;
    for item in parsed
        .get("stat")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !name.starts_with("inbound>>>") {
            continue;
        }
        let tag = name.split(">>>").nth(1).unwrap_or("");
        if tag == "api" {
            continue;
        }
        let value = item
            .get("value")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0);
        if name.contains("uplink") {
            up += value;
        } else if name.contains("downlink") {
            down += value;
        }
    }
    Some((up, down))
}

pub async fn tcp_ping(host: &str, port: u16, timeout_ms: u64) -> Option<u64> {
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        TcpStream::connect((host.trim_matches(|c| c == '[' || c == ']'), port)),
    )
    .await;
    match result {
        Ok(Ok(_)) => Some(started.elapsed().as_millis() as u64),
        _ => None,
    }
}

pub async fn ping_all(profiles: Vec<Profile>) -> Map<String, Value> {
    let results = stream::iter(profiles.into_iter().map(|p| async move {
        let ms = tcp_ping(&p.host, p.port, 3000).await;
        (p.id, ms)
    }))
    .buffer_unordered(6)
    .collect::<Vec<_>>()
    .await;
    let mut map = Map::new();
    for (id, ms) in results {
        map.insert(
            id,
            match ms {
                Some(v) => json!(v),
                None => Value::Null,
            },
        );
    }
    map
}

pub async fn socks_probe(port: u16) -> Option<u64> {
    let host = "www.gstatic.com";
    let target_port: u16 = 80;
    let started = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(6), async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        stream.write_all(&[0x05, 0x01, 0x00]).await.ok()?;
        let mut hello = [0u8; 2];
        stream.read_exact(&mut hello).await.ok()?;
        if hello[0] != 0x05 {
            return None;
        }
        let mut req = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
        req.extend_from_slice(host.as_bytes());
        req.extend_from_slice(&target_port.to_be_bytes());
        stream.write_all(&req).await.ok()?;
        let mut reply = [0u8; 4];
        stream.read_exact(&mut reply).await.ok()?;
        if reply[0] != 0x05 || reply[1] != 0x00 {
            return None;
        }
        Some(started.elapsed().as_millis() as u64)
    })
    .await;
    match result {
        Ok(v) => v,
        Err(_) => None,
    }
}

fn find_file_recursive(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(name))
                .unwrap_or(false)
        {
            return Some(path);
        }
        if path.is_dir() {
            dirs.push(path);
        }
    }
    for d in dirs {
        if let Some(hit) = find_file_recursive(&d, name) {
            return Some(hit);
        }
    }
    None
}

fn extract_zip(zip_path: &std::path::Path, out: &std::path::Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = match entry.enclosed_name() {
            Some(n) => n.to_path_buf(),
            None => continue,
        };
        let dest = out.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut output).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn emit_progress(app: &AppHandle, stage: &str, percent: u32) {
    let _ = app.emit(
        "core:progress",
        json!({ "stage": stage, "percent": percent }),
    );
}

pub async fn download_core(app: &AppHandle, shared: &Arc<Shared>) -> Result<Value, String> {
    if shared.downloading.swap(true, Ordering::SeqCst) {
        return Err("Загрузка ядра уже идёт".into());
    }
    struct DownloadGuard<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for DownloadGuard<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _download_guard = DownloadGuard(&shared.downloading);

    std::fs::create_dir_all(core_dir()).map_err(|e| e.to_string())?;
    emit_progress(app, "meta", 0);

    let client = reqwest::Client::builder()
        .user_agent("APFK/1.0")
        .build()
        .map_err(|e| e.to_string())?;
    let release: Value = client
        .get("https://api.github.com/repos/XTLS/Xray-core/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| {
            format!(
                "GitHub API: {}. Повторите позже или укажите xray.exe вручную.",
                e.status().map(|s| s.as_u16()).unwrap_or(0)
            )
        })?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let asset = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .map(|n| n.eq_ignore_ascii_case("Xray-windows-64.zip"))
                .unwrap_or(false)
        })
        .or_else(|| {
            assets.iter().find(|a| {
                let n = a
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                n.contains("windows-64") && n.ends_with(".zip")
            })
        })
        .ok_or("В релизе не найден архив Xray для Windows x64")?;
    let url = asset
        .get("browser_download_url")
        .and_then(|v| v.as_str())
        .ok_or("В релизе нет ссылки на архив")?;
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("latest");

    emit_progress(app, "download", 0);
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| {
            format!(
                "Загрузка ядра: HTTP {}",
                e.status().map(|s| s.as_u16()).unwrap_or(0)
            )
        })?;
    let total = response.content_length().unwrap_or(0);
    let zip_path = user_dir().join("xray-download.zip");
    let mut file = tokio::fs::File::create(&zip_path)
        .await
        .map_err(|e| e.to_string())?;
    let mut received: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        received += chunk.len() as u64;
        if total > 0 {
            emit_progress(app, "download", ((received * 100 / total) as u32).min(100));
        }
    }
    drop(file);

    emit_progress(app, "extract", 100);
    let tmp_dir = user_dir().join("xray-extract");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let zip_clone = zip_path.clone();
    let tmp_clone = tmp_dir.clone();
    tauri::async_runtime::spawn_blocking(move || extract_zip(&zip_clone, &tmp_clone))
        .await
        .map_err(|e| e.to_string())??;

    let found = find_file_recursive(&tmp_dir, "xray.exe").ok_or("В архиве не найден xray.exe")?;
    std::fs::create_dir_all(core_dir()).map_err(|e| e.to_string())?;
    let dest = core_dir().join("xray.exe");
    std::fs::copy(&found, &dest).map_err(|e| e.to_string())?;
    if let Some(version) = find_file_recursive(&tmp_dir, "version.txt") {
        let _ = std::fs::copy(version, core_dir().join("version.txt"));
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let _ = std::fs::remove_file(&zip_path);
    emit_progress(app, "done", 100);
    log(
        app,
        shared,
        "app",
        format!("Ядро Xray установлено: {} ({})", dest.display(), tag),
    );
    emit_state(app, shared);
    Ok(json!({ "path": dest.to_string_lossy(), "version": tag }))
}

pub fn shutdown(shared: &Arc<Shared>) {
    shared.stats_gen.fetch_add(1, Ordering::SeqCst);
    let mut rt = shared.rt.lock().unwrap();
    if rt.proxy_on {
        let _ = crate::proxy::disable();
        rt.proxy_on = false;
    }
    if let Some(mut child) = rt.child.take() {
        let pid = child.id();
        let _ = child.kill();
        let _ = child.wait();
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    rt.pid = None;
    rt.status = "stopped".into();
}
