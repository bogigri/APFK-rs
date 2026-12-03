use crate::state::{Params, Profile, Settings, Shadowsocks, Trojan, Vless, Vmess};
use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use base64::Engine;
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

pub fn uid() -> String {
    Uuid::new_v4().simple().to_string()[..16].to_string()
}

pub fn b64decode(s: &str) -> Result<String, String> {
    let cleaned: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    let mut padded = cleaned.clone();
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    let bytes = STANDARD
        .decode(padded.as_bytes())
        .or_else(|_| URL_SAFE.decode(cleaned.as_bytes()))
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn safe_decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().to_string()
}

fn clean_host(h: &str) -> String {
    h.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        .to_string()
}

fn split_host_port(value: &str) -> (String, u16) {
    let v = value.trim();
    if v.starts_with('[') {
        if let Some(end) = v.find(']') {
            let host = clean_host(&v[..=end]);
            let port = v[end + 1..]
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(0);
            return (host, port);
        }
    }
    match v.rsplit_once(':') {
        Some((host, port)) => (clean_host(host), port.parse::<u16>().unwrap_or(0)),
        None => (clean_host(v), 0),
    }
}

fn decode_name(hash: Option<&str>) -> String {
    match hash {
        Some(h) if !h.is_empty() => safe_decode(h),
        _ => String::new(),
    }
}

fn query_map(raw: &str) -> std::collections::HashMap<String, String> {
    let q_index = raw.find('?');
    let h_index = raw.find('#');
    let start = match q_index {
        Some(i) => i + 1,
        None => return std::collections::HashMap::new(),
    };
    let end = h_index.unwrap_or(raw.len());
    if start > end {
        return std::collections::HashMap::new();
    }
    let mut map = std::collections::HashMap::new();
    for (k, v) in url::form_urlencoded::parse(raw[start..end].as_bytes()) {
        map.entry(k.into_owned()).or_insert_with(|| v.into_owned());
    }
    map
}

fn q(map: &std::collections::HashMap<String, String>, key: &str) -> String {
    map.get(key).cloned().unwrap_or_default()
}

pub fn parse_uri(uri: &str) -> Result<Option<Profile>, String> {
    let raw = uri.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("vmess://") {
        return parse_vmess(raw);
    }
    if lower.starts_with("ss://") {
        return parse_shadowsocks(raw);
    }

    let u = match Url::parse(raw) {
        Ok(u) => u,
        Err(_) => return Ok(None),
    };
    let scheme = u.scheme().to_ascii_lowercase();
    if !["vless", "trojan", "socks", "http", "https"].contains(&scheme.as_str()) {
        return Ok(None);
    }

    let map = query_map(raw);
    let host = clean_host(u.host_str().unwrap_or(""));
    if host.is_empty() {
        return Ok(None);
    }

    let default_port: u16 = match scheme.as_str() {
        "https" => 443,
        "http" => 80,
        _ => 1080,
    };
    let port = u.port().unwrap_or(default_port);
    let security = {
        let s = q(&map, "security");
        if s.is_empty() {
            if scheme == "trojan" || scheme == "https" {
                "tls".to_string()
            } else {
                "none".to_string()
            }
        } else {
            s
        }
    };
    let params = Params {
        server: host.clone(),
        port,
        net: {
            let n = q(&map, "type");
            if n.is_empty() {
                "tcp".into()
            } else {
                n
            }
        },
        security,
        sni: {
            let s = q(&map, "sni");
            if s.is_empty() {
                q(&map, "peer")
            } else {
                s
            }
        },
        host: q(&map, "host"),
        path: {
            let p = q(&map, "path");
            if p.is_empty() {
                q(&map, "serviceName")
            } else {
                p
            }
        },
        flow: q(&map, "flow"),
        fp: q(&map, "fp"),
        pbk: q(&map, "pbk"),
        sid: q(&map, "sid"),
        spx: q(&map, "spx"),
        alpn: q(&map, "alpn"),
        header_type: q(&map, "headerType"),
        seed: q(&map, "seed"),
        quic_security: q(&map, "quicSecurity"),
        quic_key: q(&map, "key"),
        insecure: q(&map, "allowInsecure") == "1" || q(&map, "insecure") == "1",
    };

    let fragment = decode_name(u.fragment());
    let username = safe_decode(u.username());
    let password = safe_decode(u.password().unwrap_or(""));

    let profile = if scheme == "vless" {
        if username.is_empty() {
            return Ok(None);
        }
        Profile {
            id: uid(),
            name: if fragment.is_empty() {
                format!("{}:{}", host, port)
            } else {
                fragment
            },
            protocol: "vless".into(),
            host: host.clone(),
            port,
            link: raw.to_string(),
            added_at: crate::state::now_ms(),
            sub_id: None,
            vless: Some(Vless {
                id: username,
                flow: params.flow.clone(),
                params,
            }),
            vmess: None,
            trojan: None,
            ss: None,
            auth: None,
        }
    } else if scheme == "trojan" {
        if username.is_empty() {
            return Ok(None);
        }
        Profile {
            id: uid(),
            name: if fragment.is_empty() {
                format!("{}:{}", host, port)
            } else {
                fragment
            },
            protocol: "trojan".into(),
            host: host.clone(),
            port,
            link: raw.to_string(),
            added_at: crate::state::now_ms(),
            sub_id: None,
            vless: None,
            vmess: None,
            trojan: Some(Trojan {
                password: username,
                params,
            }),
            ss: None,
            auth: None,
        }
    } else {
        let protocol = if scheme == "https" || scheme == "http" {
            "http"
        } else {
            "socks"
        };
        Profile {
            id: uid(),
            name: if fragment.is_empty() {
                format!("{}:{}", host, port)
            } else {
                fragment
            },
            protocol: protocol.into(),
            host: host.clone(),
            port: if port == 0 { 1080 } else { port },
            link: raw.to_string(),
            added_at: crate::state::now_ms(),
            sub_id: None,
            vless: None,
            vmess: None,
            trojan: None,
            ss: None,
            auth: Some(crate::state::Auth { username, password }),
        }
    };
    Ok(Some(profile))
}

fn value_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn parse_vmess(raw: &str) -> Result<Option<Profile>, String> {
    let body = raw[8..]
        .split('#')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("");
    let decoded = match b64decode(body) {
        Ok(d) => d,
        Err(_) => return Ok(None),
    };
    let j: Value = match serde_json::from_str(&decoded) {
        Ok(j) => j,
        Err(_) => return Ok(None),
    };
    let add = clean_host(&value_str(&j, "add"));
    let id = value_str(&j, "id");
    if add.is_empty() || id.is_empty() {
        return Ok(None);
    }
    let port: u16 = value_str(&j, "port").parse().unwrap_or(443);
    let net = {
        let n = value_str(&j, "net").to_ascii_lowercase();
        if n.is_empty() {
            "tcp".into()
        } else {
            n
        }
    };
    let tls = value_str(&j, "tls");
    let security = if tls == "tls" || tls == "reality" {
        tls.clone()
    } else {
        "none".into()
    };
    let params = Params {
        server: add.clone(),
        port,
        net,
        security,
        sni: value_str(&j, "sni"),
        host: value_str(&j, "host"),
        path: value_str(&j, "path"),
        flow: String::new(),
        fp: value_str(&j, "fp"),
        pbk: value_str(&j, "pbk"),
        sid: value_str(&j, "sid"),
        spx: String::new(),
        alpn: value_str(&j, "alpn"),
        header_type: value_str(&j, "type"),
        seed: value_str(&j, "seed"),
        quic_security: String::new(),
        quic_key: String::new(),
        insecure: false,
    };
    if tls == "reality" && params.pbk.is_empty() {
        return Ok(None);
    }
    let name = {
        let ps = value_str(&j, "ps");
        if ps.is_empty() {
            format!("{}:{}", add, port)
        } else {
            ps
        }
    };
    Ok(Some(Profile {
        id: uid(),
        name,
        protocol: "vmess".into(),
        host: add,
        port,
        link: raw.to_string(),
        added_at: crate::state::now_ms(),
        sub_id: None,
        vless: None,
        vmess: Some(Vmess {
            id,
            alter_id: value_str(&j, "aid").parse().unwrap_or(0),
            cipher: {
                let c = value_str(&j, "scy");
                if c.is_empty() {
                    "auto".into()
                } else {
                    c
                }
            },
            params,
        }),
        trojan: None,
        ss: None,
        auth: None,
    }))
}

fn is_b64ish(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
}

fn parse_shadowsocks(raw: &str) -> Result<Option<Profile>, String> {
    let mut rest = &raw[5..];
    let name = match rest.find('#') {
        Some(i) => {
            let n = decode_name(Some(&rest[i + 1..]));
            rest = &rest[..i];
            n
        }
        None => String::new(),
    };
    let mut query = String::new();
    if let Some(i) = rest.find('?') {
        query = rest[i + 1..].to_string();
        rest = &rest[..i];
    }

    let (method, password, host, port) = if let Some(at) = rest.rfind('@') {
        let userinfo = &rest[..at];
        let hostport = rest[at + 1..].trim_end_matches('/');
        let mut decoded = String::new();
        if is_b64ish(userinfo) {
            if let Ok(d) = b64decode(userinfo) {
                decoded = d;
            }
        }
        if !decoded.contains(':') {
            decoded = safe_decode(userinfo);
        }
        let (method, password) = match decoded.find(':') {
            Some(ci) => (decoded[..ci].to_string(), decoded[ci + 1..].to_string()),
            None => (String::new(), String::new()),
        };
        let (host, port) = split_host_port(hostport);
        (method, password, host, port)
    } else {
        let decoded = match b64decode(rest) {
            Ok(d) => d,
            Err(_) => return Ok(None),
        };
        let at = match decoded.rfind('@') {
            Some(a) => a,
            None => return Ok(None),
        };
        let cred = &decoded[..at];
        let ci = match cred.find(':') {
            Some(c) => c,
            None => return Ok(None),
        };
        let (host, port) = split_host_port(decoded[at + 1..].trim_end_matches('/'));
        (
            cred[..ci].to_string(),
            cred[ci + 1..].to_string(),
            host,
            port,
        )
    };

    if method.is_empty() || host.is_empty() || port == 0 {
        return Ok(None);
    }
    for (k, _) in url::form_urlencoded::parse(query.as_bytes()) {
        if k == "plugin" {
            return Err("Shadowsocks-плагины (obfs, v2ray-plugin) не поддерживаются".into());
        }
    }

    Ok(Some(Profile {
        id: uid(),
        name: if name.is_empty() {
            format!("{}:{}", host, port)
        } else {
            name
        },
        protocol: "ss".into(),
        host: host.clone(),
        port,
        link: raw.to_string(),
        added_at: crate::state::now_ms(),
        sub_id: None,
        vless: None,
        vmess: None,
        trojan: None,
        ss: Some(Shadowsocks { method, password }),
        auth: None,
    }))
}

fn stream_settings(p: &Params) -> Result<Value, String> {
    let mut s = json!({
        "network": if p.net.is_empty() { "tcp" } else { p.net.as_str() },
        "security": if p.security == "reality" { "reality" } else if p.security == "tls" { "tls" } else { "none" }
    });
    let network = s["network"].as_str().unwrap_or("tcp").to_string();

    match network.as_str() {
        "tcp" => {
            if p.header_type == "http" {
                let mut headers = serde_json::Map::new();
                if !p.host.is_empty() {
                    headers.insert("Host".into(), json!([p.host]));
                }
                s["tcpSettings"] = json!({
                    "header": {
                        "type": "http",
                        "request": {
                            "path": [if p.path.is_empty() { "/" } else { p.path.as_str() }],
                            "headers": headers
                        }
                    }
                });
            }
        }
        "ws" => {
            let mut headers = serde_json::Map::new();
            if !p.host.is_empty() {
                headers.insert("Host".into(), json!(p.host));
            }
            s["wsSettings"] = json!({
                "path": if p.path.is_empty() { "/" } else { p.path.as_str() },
                "headers": headers
            });
        }
        "grpc" => {
            s["grpcSettings"] = json!({
                "serviceName": p.path.clone(),
                "multiMode": false
            });
        }
        "h2" | "http" => {
            s["network"] = json!("h2");
            s["httpSettings"] = json!({
                "path": if p.path.is_empty() { "/" } else { p.path.as_str() },
                "host": if p.host.is_empty() { json!([]) } else { json!([p.host.clone()]) }
            });
        }
        "httpupgrade" => {
            s["httpupgradeSettings"] = json!({
                "path": if p.path.is_empty() { "/" } else { p.path.as_str() },
                "host": p.host.clone()
            });
        }
        "xhttp" => {
            s["xhttpSettings"] = json!({
                "path": if p.path.is_empty() { "/" } else { p.path.as_str() },
                "host": p.host.clone()
            });
        }
        "kcp" => {
            s["kcpSettings"] = json!({
                "header": { "type": if p.header_type.is_empty() { "none" } else { p.header_type.as_str() } },
                "seed": p.seed.clone()
            });
        }
        "quic" => {
            s["quicSettings"] = json!({
                "security": if p.quic_security.is_empty() { "none" } else { p.quic_security.as_str() },
                "key": p.quic_key.clone(),
                "header": { "type": if p.header_type.is_empty() { "none" } else { p.header_type.as_str() } }
            });
        }
        _ => {}
    }

    let security = s["security"].as_str().unwrap_or("none").to_string();
    let server = if p.server.is_empty() {
        p.sni.clone()
    } else {
        p.server.clone()
    };
    let sni = if p.sni.is_empty() {
        server
    } else {
        p.sni.clone()
    };
    if security == "tls" {
        let mut tls = json!({
            "serverName": sni,
            "allowInsecure": p.insecure,
            "fingerprint": if p.fp.is_empty() { "chrome" } else { p.fp.as_str() }
        });
        if !p.alpn.is_empty() {
            let alpn: Vec<String> = p
                .alpn
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            tls["alpn"] = json!(alpn);
        }
        s["tlsSettings"] = tls;
    } else if security == "reality" {
        if p.pbk.is_empty() {
            return Err("В ссылке Reality нет public key (pbk)".into());
        }
        s["realitySettings"] = json!({
            "serverName": sni,
            "fingerprint": if p.fp.is_empty() { "chrome" } else { p.fp.as_str() },
            "publicKey": p.pbk.clone(),
            "shortId": p.sid.clone(),
            "spiderX": "/"
        });
    }
    Ok(s)
}

pub fn outbound_for(profile: &Profile) -> Result<Value, String> {
    let parsed = parse_uri(&profile.link)?.ok_or("Не удалось разобрать ссылку профиля")?;

    if parsed.protocol == "vless" {
        let v = parsed.vless.ok_or("Повреждён профиль VLESS")?;
        let stream = stream_settings(&v.params)?;
        let user = if v.flow.is_empty() {
            json!({ "id": v.id, "encryption": "none" })
        } else {
            json!({ "id": v.id, "encryption": "none", "flow": v.flow })
        };
        return Ok(json!({
            "tag": "proxy",
            "protocol": "vless",
            "settings": { "vnext": [{ "address": parsed.host, "port": parsed.port, "users": [user] }] },
            "streamSettings": stream
        }));
    }

    if parsed.protocol == "vmess" {
        let v = parsed.vmess.ok_or("Повреждён профиль VMess")?;
        let stream = stream_settings(&v.params)?;
        return Ok(json!({
            "tag": "proxy",
            "protocol": "vmess",
            "settings": { "vnext": [{
                "address": parsed.host,
                "port": parsed.port,
                "users": [{ "id": v.id, "alterId": v.alter_id, "security": v.cipher }]
            }] },
            "streamSettings": stream
        }));
    }

    if parsed.protocol == "trojan" {
        let t = parsed.trojan.ok_or("Повреждён профиль Trojan")?;
        let stream = stream_settings(&t.params)?;
        return Ok(json!({
            "tag": "proxy",
            "protocol": "trojan",
            "settings": { "servers": [{ "address": parsed.host, "port": parsed.port, "password": t.password }] },
            "streamSettings": stream
        }));
    }

    if parsed.protocol == "ss" {
        let ss = parsed.ss.ok_or("Повреждён профиль Shadowsocks")?;
        return Ok(json!({
            "tag": "proxy",
            "protocol": "shadowsocks",
            "settings": { "servers": [{ "address": parsed.host, "port": parsed.port, "method": ss.method, "password": ss.password }] }
        }));
    }

    if parsed.protocol == "socks" || parsed.protocol == "http" {
        let auth = parsed.auth.unwrap_or_default();
        let mut server = json!({ "address": parsed.host, "port": parsed.port });
        if !auth.username.is_empty() {
            server["users"] = json!([{ "user": auth.username, "pass": auth.password }]);
        }
        return Ok(json!({
            "tag": "proxy",
            "protocol": parsed.protocol,
            "settings": { "servers": [server] }
        }));
    }

    Err(format!("Неизвестный протокол: {}", parsed.protocol))
}

pub fn build_config(settings: &Settings, profile: &Profile) -> Result<Value, String> {
    let proxy = outbound_for(profile)?;
    let mut rules = vec![json!({ "type": "field", "inboundTag": ["api"], "outboundTag": "api" })];
    if settings.bypass_local {
        rules.push(json!({
            "type": "field",
            "ip": [
                "10.0.0.0/8",
                "172.16.0.0/12",
                "192.168.0.0/16",
                "127.0.0.0/8",
                "169.254.0.0/16",
                "fc00::/7",
                "fe80::/10",
                "::1/128"
            ],
            "outboundTag": "direct"
        }));
    }
    rules.push(json!({ "type": "field", "network": "tcp,udp", "outboundTag": "proxy" }));

    Ok(json!({
        "log": { "loglevel": "warning", "access": "none" },
        "stats": {},
        "api": { "tag": "api", "services": ["StatsService"] },
        "policy": { "system": { "statsInboundUplink": true, "statsInboundDownlink": true } },
        "dns": { "servers": ["1.1.1.1", "8.8.8.8"], "queryStrategy": "UseIP" },
        "inbounds": [
            {
                "tag": "socks",
                "listen": "127.0.0.1",
                "port": settings.socks_port,
                "protocol": "socks",
                "settings": { "auth": "noauth", "udp": true },
                "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] }
            },
            {
                "tag": "http",
                "listen": "127.0.0.1",
                "port": settings.http_port,
                "protocol": "http",
                "settings": { "allowTransparent": false }
            },
            {
                "tag": "api",
                "listen": "127.0.0.1",
                "port": crate::state::API_PORT,
                "protocol": "dokodemo-door",
                "settings": { "address": "127.0.0.1" }
            }
        ],
        "outbounds": [
            proxy,
            { "tag": "direct", "protocol": "freedom" },
            { "tag": "block", "protocol": "blackhole" }
        ],
        "routing": { "domainStrategy": "AsIs", "rules": rules }
    }))
}

pub fn parse_subscription_text(text: &str) -> Vec<Profile> {
    let mut body = text.trim_start_matches('\u{feff}').trim().to_string();
    if body.is_empty() {
        return Vec::new();
    }
    if !body.contains("://") {
        if let Ok(decoded) = b64decode(&body) {
            if decoded.contains("://") {
                body = decoded;
            }
        }
    }
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if !(lower.starts_with("vless://")
            || lower.starts_with("vmess://")
            || lower.starts_with("trojan://")
            || lower.starts_with("ss://")
            || lower.starts_with("socks://")
            || lower.starts_with("http://")
            || lower.starts_with("https://"))
        {
            continue;
        }
        if let Ok(Some(p)) = parse_uri(line) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Settings;

    #[test]
    fn parses_vless_reality() {
        let link = "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&security=reality&pbk=pubkey&sni=example.com&flow=xtls-rprx-vision&sid=ab12#%D0%A2%D0%B5%D1%81%D1%82";
        let p = parse_uri(link).unwrap().unwrap();
        assert_eq!(p.protocol, "vless");
        assert_eq!(p.port, 443);
        assert_eq!(p.name, "Тест");
        let vless = p.vless.as_ref().unwrap();
        assert_eq!(vless.id, "11111111-1111-1111-1111-111111111111");
        assert_eq!(vless.params.pbk, "pubkey");
        assert_eq!(vless.params.sid, "ab12");
        assert_eq!(vless.flow, "xtls-rprx-vision");

        let settings = Settings::default();
        let config = build_config(&settings, &p).unwrap();
        assert_eq!(
            config["outbounds"][0]["streamSettings"]["realitySettings"]["publicKey"],
            "pubkey"
        );
        assert_eq!(config["outbounds"][0]["protocol"], "vless");
    }

    #[test]
    fn parses_trojan_default_tls() {
        let p = parse_uri("trojan://secret@example.com:8443?sni=example.com#Trojan")
            .unwrap()
            .unwrap();
        assert_eq!(p.protocol, "trojan");
        assert_eq!(p.port, 8443);
        let trojan = p.trojan.unwrap();
        assert_eq!(trojan.password, "secret");
        assert_eq!(trojan.params.security, "tls");
        assert_eq!(trojan.params.sni, "example.com");
    }

    #[test]
    fn parses_shadowsocks_base64_userinfo() {
        let userinfo = STANDARD.encode("aes-256-gcm:pass word");
        let link = format!("ss://{}@1.2.3.4:8388#SS", userinfo);
        let p = parse_uri(&link).unwrap().unwrap();
        assert_eq!(p.protocol, "ss");
        assert_eq!(p.port, 8388);
        let ss = p.ss.unwrap();
        assert_eq!(ss.method, "aes-256-gcm");
        assert_eq!(ss.password, "pass word");
    }

    #[test]
    fn parses_vmess_base64_json() {
        let json = json!({
            "v": "2",
            "ps": "VM",
            "add": "1.1.1.1",
            "port": "443",
            "id": "11111111-1111-1111-1111-111111111111",
            "aid": "0",
            "net": "ws",
            "type": "none",
            "host": "cdn.example.com",
            "path": "/ws",
            "tls": "tls",
            "sni": "cdn.example.com"
        });
        let link = format!("vmess://{}", STANDARD.encode(json.to_string()));
        let p = parse_uri(&link).unwrap().unwrap();
        assert_eq!(p.protocol, "vmess");
        assert_eq!(p.name, "VM");
        let vmess = p.vmess.unwrap();
        assert_eq!(vmess.params.net, "ws");
        assert_eq!(vmess.params.security, "tls");
        assert_eq!(vmess.params.path, "/ws");
    }

    #[test]
    fn parses_socks_and_http() {
        let socks = parse_uri("socks://user:pass@127.0.0.1:1080#Socks")
            .unwrap()
            .unwrap();
        assert_eq!(socks.protocol, "socks");
        assert_eq!(socks.auth.unwrap().username, "user");

        let http = parse_uri("http://example.com#Web").unwrap().unwrap();
        assert_eq!(http.protocol, "http");
        assert_eq!(http.port, 80);
    }

    #[test]
    fn parses_base64_subscription() {
        let text = "vless://id@a.example:443#A\ntrojan://pass@b.example:443#B";
        let encoded = STANDARD.encode(text);
        let list = parse_subscription_text(&encoded);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "A");
        assert_eq!(list[1].protocol, "trojan");
    }

    #[test]
    fn rejects_unsupported_links() {
        assert!(parse_uri("ftp://example.com").unwrap().is_none());
        assert!(parse_uri("not a link").unwrap().is_none());
        let plugin = format!(
            "ss://{}@1.2.3.4:8388?plugin=obfs-local#P",
            STANDARD.encode("aes-256-gcm:pass")
        );
        assert!(parse_uri(&plugin).is_err());
    }
}
