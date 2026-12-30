use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

use crate::config::{AppConfig, ClashSyncConfig};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashProfileItem {
    pub uid: String,
    pub name: String,
    pub file: String,
    pub is_current: bool,
    pub has_target_node: bool,
    pub node_ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashNodeInfo {
    pub name: String,
    pub server: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashStatusInfo {
    pub verge_dir: String,
    pub verge_found: bool,
    pub mihomo_running: bool,
    pub pipe_name: String,
    pub mihomo_version: String,
    pub active_profile_name: String,
    pub active_profile_file: String,
    pub node_name: String,
    pub node_current_ip: String,
    pub matched_node_in_active: bool,
    pub available_nodes: Vec<String>,
    pub available_node_details: Vec<ClashNodeInfo>,
    pub other_profile_ip_matches: Vec<String>,
    pub local_profiles: Vec<ClashProfileItem>,
    pub detected_direct_port: Option<u16>,
    pub detected_mixed_port: Option<u16>,
    pub detected_node_probe_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectPortOutcome {
    pub port: u16,
    pub proxy_url: String,
    pub injected: bool,
    pub reloaded: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeMatchOutcome {
    pub matched: bool,
    pub node_name: String,
    pub matched_count: usize,
    pub other_profiles: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub mode: String,
    pub target: String,
    pub latency_ms: Option<u64>,
    pub status_code: Option<u16>,
    pub baseline_ok: Option<bool>,
    pub message: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashSyncResult {
    pub ok: bool,
    pub updated_files: Vec<String>,
    pub reloaded: bool,
    pub closed_connections: bool,
    pub message: String,
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

pub fn discover_mihomo_pipe() -> Option<String> {
    let entries = fs::read_dir(r"\\.\pipe\").ok()?;
    let mut production: Option<String> = None;
    let mut fallback: Option<String> = None;

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("verge-mihomo-production-") {
            production = Some(name);
            break;
        } else if lower.starts_with("verge-mihomo-") && fallback.is_none() {
            fallback = Some(name);
        }
    }
    production.or(fallback)
}

#[derive(Debug)]
struct RawHttpResponse {
    status_code: u16,
    body: String,
}

fn pipe_http_request(
    pipe_name: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    secret: &str,
    connect_timeout_ms: u32,
) -> Result<RawHttpResponse, String> {
    let full_path = if pipe_name.starts_with(r"\\.\pipe\") {
        pipe_name.to_string()
    } else {
        format!(r"\\.\pipe\{}", pipe_name)
    };

    let mut wide: Vec<u16> = full_path.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let _ = WaitNamedPipeW(wide.as_ptr(), connect_timeout_ms);
    }

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&full_path)
        .map_err(|e| format!("无法连接 Mihomo 命名管道 ({}): {}", pipe_name, e))?;

    let mut req = format!("{} {} HTTP/1.0\r\nHost: localhost\r\n", method, path);
    if !secret.trim().is_empty() {
        req.push_str(&format!("Authorization: Bearer {}\r\n", secret.trim()));
    }
    if let Some(b) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", b.as_bytes().len()));
        req.push_str("\r\n");
        req.push_str(b);
    } else {
        req.push_str("\r\n");
    }

    file.write_all(req.as_bytes())
        .map_err(|e| format!("写入 Mihomo 命名管道失败: {}", e))?;
    file.flush()
        .map_err(|e| format!("刷新 Mihomo 命名管道失败: {}", e))?;

    let mut raw = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > 2 * 1024 * 1024 {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
            Err(e) => return Err(format!("读取 Mihomo 响应失败: {}", e)),
        }
    }

    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, resp_body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b),
        None => match text.split_once("\n\n") {
            Some((h, b)) => (h, b),
            None => return Err(format!("Mihomo 响应格式异常: {}", text)),
        },
    };
    let status_line = head.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("无法解析状态码: {}", status_line))?;

    Ok(RawHttpResponse {
        status_code,
        body: resp_body.trim().to_string(),
    })
}

fn controller_request(
    clash_cfg: &ClashSyncConfig,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout_secs: u64,
) -> Result<RawHttpResponse, String> {
    if clash_cfg.reload_via_pipe || clash_cfg.http_controller_url.trim().is_empty() {
        if let Some(pipe) = discover_mihomo_pipe() {
            return pipe_http_request(
                &pipe,
                method,
                path,
                body,
                &clash_cfg.http_controller_secret,
                2000,
            );
        }
    }

    let base = clash_cfg.http_controller_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("未发现运行中的 Clash Verge / Mihomo 命名管道，且未配置 HTTP 控制器地址".into());
    }
    let url = format!("{}{}", base, path);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(timeout_secs))
        .build();

    let mut req = agent.request(method, &url);
    if !clash_cfg.http_controller_secret.trim().is_empty() {
        req = req.set(
            "Authorization",
            &format!("Bearer {}", clash_cfg.http_controller_secret.trim()),
        );
    }

    let resp = if let Some(b) = body {
        req.set("Content-Type", "application/json").send_string(b)
    } else {
        req.call()
    };

    match resp {
        Ok(r) => {
            let status_code = r.status();
            let text = r.into_string().unwrap_or_default();
            Ok(RawHttpResponse {
                status_code,
                body: text.trim().to_string(),
            })
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            Ok(RawHttpResponse {
                status_code: code,
                body: text.trim().to_string(),
            })
        }
        Err(e) => Err(format!("请求 Clash HTTP 控制器失败: {}", e)),
    }
}

fn unquote_yaml_scalar(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn strip_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double => {
                if i == 0 || bytes[i - 1].is_ascii_whitespace() {
                    return val[..i].trim_end();
                }
            }
            _ => {}
        }
    }
    val.trim_end()
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

/// Extract `(proxy_name, server_value)` pairs from a Clash/Mihomo YAML file.
pub fn extract_proxies_from_yaml(content: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut in_proxies = false;
    let mut proxies_indent = 0usize;
    let mut item_indent: Option<usize> = None;
    let mut cur_name = String::new();
    let mut cur_server = String::new();

    let flush = |name: &mut String, server: &mut String, out: &mut Vec<(String, String)>| {
        if !name.is_empty() {
            out.push((std::mem::take(name), std::mem::take(server)));
        } else {
            server.clear();
        }
    };

    for line in &lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);

        if !in_proxies {
            if trimmed == "proxies:" || trimmed.starts_with("proxies:") {
                let after = trimmed["proxies:".len()..].trim();
                if after.is_empty() || after.starts_with('#') {
                    in_proxies = true;
                    proxies_indent = ind;
                    item_indent = None;
                }
            }
            continue;
        }

        // Check if we exited `proxies:` block
        if ind <= proxies_indent && !trimmed.starts_with('-') {
            flush(&mut cur_name, &mut cur_server, &mut result);
            break;
        }

        if trimmed.starts_with('-') {
            if item_indent.is_none() || Some(ind) == item_indent {
                flush(&mut cur_name, &mut cur_server, &mut result);
                item_indent = Some(ind);
                let after_dash = trimmed[1..].trim();
                if after_dash.starts_with('{') && after_dash.ends_with('}') {
                    // Inline flow mapping
                    let inner = &after_dash[1..after_dash.len() - 1];
                    let mut n = String::new();
                    let mut s = String::new();
                    for part in inner.split(',') {
                        if let Some((k, v)) = part.split_once(':') {
                            match k.trim() {
                                "name" => n = unquote_yaml_scalar(v),
                                "server" => s = unquote_yaml_scalar(v),
                                _ => {}
                            }
                        }
                    }
                    if !n.is_empty() {
                        result.push((n, s));
                    }
                    continue;
                }
                if let Some((k, v)) = after_dash.split_once(':') {
                    let clean_v = unquote_yaml_scalar(strip_inline_comment(v));
                    match k.trim() {
                        "name" => cur_name = clean_v,
                        "server" => cur_server = clean_v,
                        _ => {}
                    }
                }
                continue;
            }
        }

        if let Some(ii) = item_indent {
            if ind > ii {
                if let Some((k, v)) = trimmed.split_once(':') {
                    let key = k.trim();
                    let clean_v = unquote_yaml_scalar(strip_inline_comment(v));
                    match key {
                        "name" => cur_name = clean_v,
                        "server" => cur_server = clean_v,
                        _ => {}
                    }
                }
            }
        }
    }

    flush(&mut cur_name, &mut cur_server, &mut result);
    result
}

/// Detect direct listener port (`proxy: DIRECT`) from a Clash profile YAML if present.
pub fn detect_direct_listener_port(content: &str) -> Option<u16> {
    let mut in_listeners = false;
    let mut listeners_indent = 0usize;
    let mut cur_port: Option<u16> = None;
    let mut cur_is_direct = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);
        if !in_listeners {
            if trimmed == "listeners:" || trimmed.starts_with("listeners:") {
                let after = trimmed["listeners:".len()..].trim();
                if after.is_empty() || after.starts_with('#') {
                    in_listeners = true;
                    listeners_indent = ind;
                }
            }
            continue;
        }
        if ind <= listeners_indent && !trimmed.starts_with('-') {
            if cur_is_direct && cur_port.is_some() {
                return cur_port;
            }
            break;
        }
        if trimmed.starts_with('-') {
            if cur_is_direct && cur_port.is_some() {
                return cur_port;
            }
            cur_port = None;
            cur_is_direct = false;
            let after = trimmed[1..].trim();
            if after.starts_with('{') && after.ends_with('}') {
                let inner = &after[1..after.len() - 1];
                let mut p: Option<u16> = None;
                let mut is_dir = false;
                for part in inner.split(',') {
                    if let Some((k, v)) = part.split_once(':') {
                        let cv = unquote_yaml_scalar(v);
                        if k.trim() == "proxy" && cv.eq_ignore_ascii_case("DIRECT") {
                            is_dir = true;
                        } else if k.trim() == "port" {
                            p = cv.parse::<u16>().ok();
                        }
                    }
                }
                if is_dir && p.is_some() {
                    return p;
                }
                continue;
            }
            if let Some((k, v)) = after.split_once(':') {
                let cv = unquote_yaml_scalar(strip_inline_comment(v));
                if k.trim() == "proxy" && cv.eq_ignore_ascii_case("DIRECT") {
                    cur_is_direct = true;
                } else if k.trim() == "port" {
                    cur_port = cv.parse::<u16>().ok();
                }
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let cv = unquote_yaml_scalar(strip_inline_comment(v));
            if k.trim() == "proxy" && cv.eq_ignore_ascii_case("DIRECT") {
                cur_is_direct = true;
            } else if k.trim() == "port" {
                cur_port = cv.parse::<u16>().ok();
            }
        }
    }
    if cur_is_direct {
        cur_port
    } else {
        None
    }
}

/// Detect top-level `mixed-port` (or fallback `port`) from Clash YAML.
pub fn detect_mixed_port(content: &str) -> Option<u16> {
    let mut http_port: Option<u16> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || indent_of(line) != 0 {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let cv = unquote_yaml_scalar(strip_inline_comment(v));
            if key == "mixed-port" {
                if let Ok(p) = cv.parse::<u16>() {
                    if p > 0 {
                        return Some(p);
                    }
                }
            } else if key == "port" && http_port.is_none() {
                if let Ok(p) = cv.parse::<u16>() {
                    if p > 0 {
                        http_port = Some(p);
                    }
                }
            }
        }
    }
    http_port
}

/// Collect local ports already configured in a Clash YAML (top-level ports + listeners).
fn collect_ports_in_yaml(content: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    let mut in_listeners = false;
    let mut listeners_indent = 0usize;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);
        if ind == 0 && !(in_listeners && trimmed.starts_with('-')) {
            if trimmed == "listeners:" || trimmed.starts_with("listeners:") {
                let after = trimmed["listeners:".len()..].trim();
                in_listeners = after.is_empty() || after.starts_with('#');
                listeners_indent = ind;
                continue;
            }
            in_listeners = false;
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                let cv = unquote_yaml_scalar(strip_inline_comment(v));
                if matches!(key, "mixed-port" | "port" | "socks-port" | "redir-port" | "tproxy-port") {
                    if let Ok(p) = cv.parse::<u16>() {
                        if p > 0 && !ports.contains(&p) {
                            ports.push(p);
                        }
                    }
                } else if key == "external-controller" {
                    if let Some((_, pstr)) = cv.rsplit_once(':') {
                        if let Ok(p) = pstr.parse::<u16>() {
                            if p > 0 && !ports.contains(&p) {
                                ports.push(p);
                            }
                        }
                    }
                }
            }
        } else if in_listeners {
            if ind <= listeners_indent && !trimmed.starts_with('-') {
                in_listeners = false;
                continue;
            }
            let effective = trimmed.trim_start_matches('-').trim();
            if effective.starts_with('{') && effective.ends_with('}') {
                for part in effective[1..effective.len() - 1].split(',') {
                    if let Some((k, v)) = part.split_once(':') {
                        if k.trim() == "port" {
                            if let Ok(p) = unquote_yaml_scalar(v).parse::<u16>() {
                                if p > 0 && !ports.contains(&p) {
                                    ports.push(p);
                                }
                            }
                        }
                    }
                }
            } else if let Some((k, v)) = effective.split_once(':') {
                if k.trim() == "port" {
                    if let Ok(p) = unquote_yaml_scalar(strip_inline_comment(v)).parse::<u16>() {
                        if p > 0 && !ports.contains(&p) {
                            ports.push(p);
                        }
                    }
                }
            }
        }
    }
    ports
}

/// Inject a Clash `DIRECT` mixed listener entry into YAML without clobbering existing listeners.
/// Returns `(updated_content, changed)`.
pub fn inject_direct_listener_in_yaml(content: &str, port: u16) -> (String, bool) {
    if detect_direct_listener_port(content).is_some() {
        return (content.to_string(), false);
    }

    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let has_trailing_nl = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    let mut listeners_line: Option<usize> = None;
    let mut listeners_inline_empty = false;
    let mut listeners_indent = 0usize;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if indent_of(line) == 0 && trimmed.starts_with("listeners:") {
            let after = strip_inline_comment(&trimmed["listeners:".len()..]).trim();
            if after.is_empty() {
                listeners_line = Some(idx);
                listeners_indent = 0;
                break;
            } else if after == "[]" {
                listeners_line = Some(idx);
                listeners_inline_empty = true;
                listeners_indent = 0;
                break;
            }
        }
    }

    if let Some(start_idx) = listeners_line {
        if listeners_inline_empty {
            lines[start_idx] = "listeners:".into();
        }

        // Find end of existing `listeners:` sequence and match its item indentation
        let mut insert_at = start_idx + 1;
        let mut item_indent: Option<usize> = None;
        for idx in (start_idx + 1)..lines.len() {
            let trimmed = lines[idx].trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let ind = indent_of(&lines[idx]);
            if ind <= listeners_indent && !trimmed.starts_with('-') {
                break;
            }
            if trimmed.starts_with('-') && item_indent.is_none() {
                item_indent = Some(ind);
            }
            insert_at = idx + 1;
        }

        let pad = " ".repeat(item_indent.unwrap_or(0));
        let entry = vec![
            format!("{}- name: azureip-guard-direct", pad),
            format!("{}  type: mixed", pad),
            format!("{}  listen: 127.0.0.1", pad),
            format!("{}  port: {}", pad, port),
            format!("{}  proxy: DIRECT", pad),
        ];
        for (offset, el) in entry.into_iter().enumerate() {
            lines.insert(insert_at + offset, el);
        }
    } else {
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
            lines.push(String::new());
        }
        lines.push("listeners:".into());
        lines.push("- name: azureip-guard-direct".into());
        lines.push("  type: mixed".into());
        lines.push("  listen: 127.0.0.1".into());
        lines.push(format!("  port: {}", port));
        lines.push("  proxy: DIRECT".into());
    }

    let mut out = lines.join(eol);
    if has_trailing_nl || !out.is_empty() {
        out.push_str(eol);
    }
    (out, true)
}

/// Check if a configured proxy URL is listening (for loopback addresses).
/// Returns `false` if empty or loopback connection fails; returns `true` for non-loopback custom proxies.
pub fn is_proxy_reachable(proxy_url: &str) -> bool {
    let trimmed = proxy_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let host_port = without_scheme.split('/').next().unwrap_or(without_scheme);
    let host_port = host_port.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(host_port);
    let Some((host, port_str)) = host_port.rsplit_once(':') else {
        return false;
    };
    let Ok(port) = port_str.parse::<u16>() else {
        return false;
    };
    let h = host.trim().trim_matches(['[', ']']);
    if h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1" {
        let addr: SocketAddr = format!("127.0.0.1:{}", port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], port)));
        TcpStream::connect_timeout(&addr, Duration::from_millis(350)).is_ok()
    } else {
        true
    }
}

/// Detect listener port targeting a specific proxy name (or matching a managed listener name).
pub fn detect_listener_port_for_proxy(content: &str, target_proxy: &str, managed_name: Option<&str>) -> Option<(u16, String, String)> {
    let target = target_proxy.trim();
    if target.is_empty() && managed_name.is_none() {
        return None;
    }
    let mut in_listeners = false;
    let mut listeners_indent = 0usize;
    let mut cur_name = String::new();
    let mut cur_port: Option<u16> = None;
    let mut cur_proxy = String::new();
    let mut managed_hit: Option<(u16, String, String)> = None;

    let check_item = |name: &str,
                      port: Option<u16>,
                      proxy: &str,
                      managed_hit: &mut Option<(u16, String, String)>|
     -> Option<(u16, String, String)> {
        let p = port?;
        if !target.is_empty() && proxy == target {
            return Some((p, name.to_string(), proxy.to_string()));
        }
        if let Some(mn) = managed_name {
            if name == mn {
                *managed_hit = Some((p, name.to_string(), proxy.to_string()));
            }
        }
        None
    };

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);
        if !in_listeners {
            if trimmed == "listeners:" || trimmed.starts_with("listeners:") {
                let after = trimmed["listeners:".len()..].trim();
                if after.is_empty() || after.starts_with('#') {
                    in_listeners = true;
                    listeners_indent = ind;
                }
            }
            continue;
        }
        if ind <= listeners_indent && !trimmed.starts_with('-') {
            if let Some(hit) = check_item(&cur_name, cur_port, &cur_proxy, &mut managed_hit) {
                return Some(hit);
            }
            break;
        }
        if trimmed.starts_with('-') {
            if let Some(hit) = check_item(&cur_name, cur_port, &cur_proxy, &mut managed_hit) {
                return Some(hit);
            }
            cur_name.clear();
            cur_port = None;
            cur_proxy.clear();
            let after = trimmed[1..].trim();
            if after.starts_with('{') && after.ends_with('}') {
                let inner = &after[1..after.len() - 1];
                let mut n = String::new();
                let mut p: Option<u16> = None;
                let mut pr = String::new();
                for part in inner.split(',') {
                    if let Some((k, v)) = part.split_once(':') {
                        let cv = unquote_yaml_scalar(v);
                        match k.trim() {
                            "name" => n = cv,
                            "port" => p = cv.parse::<u16>().ok(),
                            "proxy" => pr = cv,
                            _ => {}
                        }
                    }
                }
                if let Some(hit) = check_item(&n, p, &pr, &mut managed_hit) {
                    return Some(hit);
                }
                continue;
            }
            if let Some((k, v)) = after.split_once(':') {
                let cv = unquote_yaml_scalar(strip_inline_comment(v));
                match k.trim() {
                    "name" => cur_name = cv,
                    "port" => cur_port = cv.parse::<u16>().ok(),
                    "proxy" => cur_proxy = cv,
                    _ => {}
                }
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let cv = unquote_yaml_scalar(strip_inline_comment(v));
            match k.trim() {
                "name" => cur_name = cv,
                "port" => cur_port = cv.parse::<u16>().ok(),
                "proxy" => cur_proxy = cv,
                _ => {}
            }
        }
    }
    if let Some(hit) = check_item(&cur_name, cur_port, &cur_proxy, &mut managed_hit) {
        return Some(hit);
    }
    managed_hit
}

fn format_yaml_scalar(v: &str) -> String {
    if v.is_empty()
        || v.contains([':', '#', '{', '}', '[', ']', ',', '"', '\''])
        || v.starts_with(['-', '?', '*', '&', '!', '%', '@', '`', ' '])
        || v.ends_with(' ')
    {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_string()
    }
}

/// Upsert a named mixed listener (e.g. `azureip-guard-probe`) targeting `proxy_target` in YAML.
/// - If a listener already targets `proxy_target`, does nothing (reuses it).
/// - If a listener named `listener_name` already exists with a different `proxy:`, updates its `proxy:` in place.
/// - Otherwise inserts a new listener entry into `listeners:` (creating the block if absent).
/// Returns `(updated_content, changed, effective_port)`.
pub fn upsert_named_listener_in_yaml(
    content: &str,
    listener_name: &str,
    port: u16,
    proxy_target: &str,
) -> (String, bool, u16) {
    if let Some((existing_port, _existing_name, existing_proxy)) =
        detect_listener_port_for_proxy(content, proxy_target, Some(listener_name))
    {
        if existing_proxy == proxy_target {
            return (content.to_string(), false, existing_port);
        }
        // Existing managed listener points to an older proxy node -> update its `proxy:` line in place!
        let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
        let has_trailing_nl = content.ends_with('\n');
        let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
        let mut in_listeners = false;
        let mut listeners_indent = 0usize;
        let mut in_target_item = false;
        let mut updated = false;

        for line in lines.iter_mut() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let ind = indent_of(line);
            if !in_listeners {
                if ind == 0 && trimmed.starts_with("listeners:") {
                    let after = strip_inline_comment(&trimmed["listeners:".len()..]).trim();
                    if after.is_empty() {
                        in_listeners = true;
                        listeners_indent = ind;
                    }
                }
                continue;
            }
            if ind <= listeners_indent && !trimmed.starts_with('-') {
                break;
            }
            if trimmed.starts_with('-') {
                in_target_item = false;
                let after = trimmed[1..].trim();
                if let Some((k, v)) = after.split_once(':') {
                    if k.trim() == "name" && unquote_yaml_scalar(strip_inline_comment(v)) == listener_name {
                        in_target_item = true;
                    }
                }
                continue;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                if key == "name" && unquote_yaml_scalar(strip_inline_comment(v)) == listener_name {
                    in_target_item = true;
                } else if in_target_item && key == "proxy" {
                    if let Some(pos) = line.find("proxy:") {
                        let prefix = &line[..pos + "proxy:".len()];
                        *line = format!("{} {}", prefix, format_yaml_scalar(proxy_target));
                        updated = true;
                        break;
                    }
                }
            }
        }

        if updated {
            let mut out = lines.join(eol);
            if has_trailing_nl || !out.is_empty() {
                out.push_str(eol);
            }
            return (out, true, existing_port);
        }
    }

    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let has_trailing_nl = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    let mut listeners_line: Option<usize> = None;
    let mut listeners_inline_empty = false;
    let mut listeners_indent = 0usize;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if indent_of(line) == 0 && trimmed.starts_with("listeners:") {
            let after = strip_inline_comment(&trimmed["listeners:".len()..]).trim();
            if after.is_empty() {
                listeners_line = Some(idx);
                listeners_indent = 0;
                break;
            } else if after == "[]" {
                listeners_line = Some(idx);
                listeners_inline_empty = true;
                listeners_indent = 0;
                break;
            }
        }
    }

    let formatted_proxy = format_yaml_scalar(proxy_target);
    if let Some(start_idx) = listeners_line {
        if listeners_inline_empty {
            lines[start_idx] = "listeners:".into();
        }
        let mut insert_at = start_idx + 1;
        let mut item_indent: Option<usize> = None;
        for idx in (start_idx + 1)..lines.len() {
            let trimmed = lines[idx].trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let ind = indent_of(&lines[idx]);
            if ind <= listeners_indent && !trimmed.starts_with('-') {
                break;
            }
            if trimmed.starts_with('-') && item_indent.is_none() {
                item_indent = Some(ind);
            }
            insert_at = idx + 1;
        }

        let pad = " ".repeat(item_indent.unwrap_or(0));
        let entry = vec![
            format!("{}- name: {}", pad, listener_name),
            format!("{}  type: mixed", pad),
            format!("{}  listen: 127.0.0.1", pad),
            format!("{}  port: {}", pad, port),
            format!("{}  proxy: {}", pad, formatted_proxy),
        ];
        for (offset, el) in entry.into_iter().enumerate() {
            lines.insert(insert_at + offset, el);
        }
    } else {
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
            lines.push(String::new());
        }
        lines.push("listeners:".into());
        lines.push(format!("- name: {}", listener_name));
        lines.push("  type: mixed".into());
        lines.push("  listen: 127.0.0.1".into());
        lines.push(format!("  port: {}", port));
        lines.push(format!("  proxy: {}", formatted_proxy));
    }

    let mut out = lines.join(eol);
    if has_trailing_nl || !out.is_empty() {
        out.push_str(eol);
    }
    (out, true, port)
}

pub fn choose_free_probe_port(used_ports: &[u16]) -> Option<u16> {
    const CANDIDATES: &[u16] = &[17888, 17894, 17895, 17896, 27888, 27891, 37888];
    for &p in CANDIDATES {
        if !used_ports.contains(&p) && TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return Some(p);
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
}

pub fn is_valid_public_ipv4(s: &str) -> bool {
    match s.trim().parse::<Ipv4Addr>() {
        Ok(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_unspecified()
                && !ip.is_broadcast()
                && !ip.is_multicast()
        }
        Err(_) => false,
    }
}

pub fn choose_free_direct_port(used_ports: &[u16]) -> Option<u16> {
    const CANDIDATES: &[u16] = &[7889, 17889, 17890, 17891, 17892, 17893, 27889, 27890, 37889];
    for &p in CANDIDATES {
        if !used_ports.contains(&p) && TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return Some(p);
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
}

/// Replace `server:` for `target_node` (and optionally any sibling nodes sharing `same_old_ip`) inside `proxies:`
/// while preserving comments, indentation, and line endings.
/// Returns `Ok((updated_content, old_ip, updated_node_names, changed))`.
pub fn replace_nodes_server_in_yaml(
    content: &str,
    target_node: &str,
    same_old_ip: Option<&str>,
    new_ip: &str,
) -> Result<(String, String, Vec<String>, bool), String> {
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let has_trailing_nl = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    let mut in_proxies = false;
    let mut proxies_indent = 0usize;
    let mut item_indent: Option<usize> = None;

    // Collect line ranges for each item in `proxies:`
    let mut items: Vec<(usize, usize)> = Vec::new();
    let mut cur_start: Option<usize> = None;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);
        if !in_proxies {
            if trimmed == "proxies:" || trimmed.starts_with("proxies:") {
                let after = trimmed["proxies:".len()..].trim();
                if after.is_empty() || after.starts_with('#') {
                    in_proxies = true;
                    proxies_indent = ind;
                }
            }
            continue;
        }

        if ind <= proxies_indent && !trimmed.starts_with('-') {
            if let Some(st) = cur_start.take() {
                items.push((st, idx));
            }
            break;
        }

        if trimmed.starts_with('-') && (item_indent.is_none() || Some(ind) == item_indent) {
            if let Some(st) = cur_start.take() {
                items.push((st, idx));
            }
            item_indent = Some(ind);
            cur_start = Some(idx);
        }
    }
    if let Some(st) = cur_start.take() {
        items.push((st, lines.len()));
    }

    // First pass: find target_node's current server so sibling matching can use it even if caller omitted hint
    let mut found_target = false;
    let mut target_old_ip = String::new();
    for &(start, end) in &items {
        let first_trimmed = lines[start].trim();
        let after_dash = first_trimmed.trim_start_matches('-').trim();
        if after_dash.starts_with('{') && after_dash.ends_with('}') {
            let inner = &after_dash[1..after_dash.len() - 1];
            let mut n = String::new();
            let mut s = String::new();
            for part in inner.split(',') {
                if let Some((k, v)) = part.split_once(':') {
                    match k.trim() {
                        "name" => n = unquote_yaml_scalar(v),
                        "server" => s = unquote_yaml_scalar(v),
                        _ => {}
                    }
                }
            }
            if !target_node.is_empty() && n == target_node {
                found_target = true;
                target_old_ip = s;
                break;
            }
            continue;
        }
        let mut n = String::new();
        let mut s = String::new();
        for idx in start..end {
            let trimmed = lines[idx].trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let effective = if idx == start {
                trimmed.trim_start_matches('-').trim()
            } else {
                trimmed
            };
            if let Some((k, v)) = effective.split_once(':') {
                let cv = unquote_yaml_scalar(strip_inline_comment(v));
                match k.trim() {
                    "name" => n = cv,
                    "server" if s.is_empty() => s = cv,
                    _ => {}
                }
            }
        }
        if !target_node.is_empty() && n == target_node {
            found_target = true;
            target_old_ip = s;
            break;
        }
    }

    let sibling_old_ip: Option<String> = same_old_ip
        .filter(|ip| is_valid_public_ipv4(ip))
        .map(str::to_string)
        .or_else(|| {
            if same_old_ip.is_some() && is_valid_public_ipv4(&target_old_ip) {
                Some(target_old_ip.clone())
            } else {
                None
            }
        });

    let mut matched_any = false;
    let mut old_ip = target_old_ip.clone();
    let mut updated_names: Vec<String> = Vec::new();
    let mut changed = false;

    for (start, end) in items {
        let first_trimmed = lines[start].trim();
        let after_dash = first_trimmed.trim_start_matches('-').trim();

        // Inline flow format: - { name: Azure-Node, server: 203.0.113.10, ... }
        if after_dash.starts_with('{') && after_dash.ends_with('}') {
            let inner = &after_dash[1..after_dash.len() - 1];
            let mut node_n = String::new();
            let mut cur_srv = String::new();
            for part in inner.split(',') {
                if let Some((k, v)) = part.split_once(':') {
                    match k.trim() {
                        "name" => node_n = unquote_yaml_scalar(v),
                        "server" => cur_srv = unquote_yaml_scalar(v),
                        _ => {}
                    }
                }
            }
            let is_target = !target_node.is_empty() && node_n == target_node;
            let is_sibling = sibling_old_ip
                .as_deref()
                .map(|sip| !cur_srv.is_empty() && cur_srv == sip)
                .unwrap_or(false);
            if is_target || is_sibling {
                matched_any = true;
                if old_ip.is_empty() {
                    old_ip = cur_srv.clone();
                }
                if !node_n.is_empty() && !updated_names.contains(&node_n) {
                    updated_names.push(node_n);
                }
                if cur_srv != new_ip {
                    let rebuilt_parts: Vec<String> = inner
                        .split(',')
                        .map(|part| {
                            if let Some((k, v)) = part.split_once(':') {
                                if k.trim() == "server" {
                                    let trimmed_v = v.trim();
                                    let new_v = if trimmed_v.starts_with('"') && trimmed_v.ends_with('"') {
                                        format!("\"{}\"", new_ip)
                                    } else if trimmed_v.starts_with('\'') && trimmed_v.ends_with('\'') {
                                        format!("'{}'", new_ip)
                                    } else {
                                        new_ip.to_string()
                                    };
                                    return format!("{}: {}", k, new_v);
                                }
                            }
                            part.to_string()
                        })
                        .collect();
                    let prefix_end = lines[start].find('{').unwrap_or(0);
                    let suffix_start = lines[start].rfind('}').unwrap_or(lines[start].len());
                    lines[start] = format!(
                        "{}{{{}}}{}",
                        &lines[start][..prefix_end],
                        rebuilt_parts.join(","),
                        &lines[start][suffix_start + 1..]
                    );
                    changed = true;
                }
            }
            continue;
        }

        // Standard multi-line YAML proxy block
        let mut node_n = String::new();
        let mut cur_srv = String::new();
        let mut server_line_idx: Option<usize> = None;

        for idx in start..end {
            let trimmed = lines[idx].trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let effective = if idx == start {
                trimmed.trim_start_matches('-').trim()
            } else {
                trimmed
            };
            if let Some((k, v)) = effective.split_once(':') {
                let key = k.trim();
                if key == "name" {
                    node_n = unquote_yaml_scalar(strip_inline_comment(v));
                } else if key == "server" && server_line_idx.is_none() {
                    cur_srv = unquote_yaml_scalar(strip_inline_comment(v));
                    server_line_idx = Some(idx);
                }
            }
        }

        let is_target = !target_node.is_empty() && node_n == target_node;
        let is_sibling = sibling_old_ip
            .as_deref()
            .map(|sip| !cur_srv.is_empty() && cur_srv == sip)
            .unwrap_or(false);
        if is_target || is_sibling {
            matched_any = true;
            if let Some(sidx) = server_line_idx {
                let line = &lines[sidx];
                if let Some(colon_pos) = line.find("server:") {
                    let val_start = colon_pos + "server:".len();
                    let rest = &line[val_start..];
                    let clean_part = strip_inline_comment(rest);
                    let comment_part = &rest[clean_part.len()..];
                    let cur_val = unquote_yaml_scalar(clean_part);
                    if old_ip.is_empty() {
                        old_ip = cur_val.clone();
                    }
                    if !node_n.is_empty() && !updated_names.contains(&node_n) {
                        updated_names.push(node_n);
                    }
                    if cur_val != new_ip {
                        let trimmed_v = clean_part.trim();
                        let formatted_new = if trimmed_v.starts_with('"') && trimmed_v.ends_with('"') {
                            format!("\"{}\"", new_ip)
                        } else if trimmed_v.starts_with('\'') && trimmed_v.ends_with('\'') {
                            format!("'{}'", new_ip)
                        } else {
                            new_ip.to_string()
                        };
                        lines[sidx] = format!("{} {}{}", &line[..val_start], formatted_new, comment_part);
                        changed = true;
                    }
                }
            } else if is_target {
                return Err(format!("节点 {} 缺少 server 字段", target_node));
            }
        }
    }

    if !matched_any && !found_target {
        return Err(format!("未在配置中找到节点 {}", target_node));
    }

    let mut out = lines.join(eol);
    if has_trailing_nl {
        out.push_str(eol);
    }
    Ok((out, old_ip, updated_names, changed))
}

/// Convenience wrapper replacing a single named node's `server:` field.
#[allow(dead_code)]
pub fn replace_node_server_in_yaml(
    content: &str,
    target_node: &str,
    new_ip: &str,
) -> Result<(String, String, bool), String> {
    let (out, old, _names, changed) = replace_nodes_server_in_yaml(content, target_node, None, new_ip)?;
    Ok((out, old, changed))
}

/// Write file atomically without leaving any `.bak` backup file behind.
fn atomic_write_no_backup(path: &Path, content: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("无效文件路径")?;
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.yaml");
    let tmp_path = parent.join(format!(".{}.azureip.tmp", file_name));

    fs::write(&tmp_path, content).map_err(|e| format!("写入临时文件失败: {}", e))?;
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        // Fallback on Windows when target file is open for reading
        let write_res = fs::write(path, content);
        let _ = fs::remove_file(&tmp_path);
        write_res.map_err(|e| format!("更新文件失败 ({} / {})", rename_err, e))?;
    }
    Ok(())
}

/// Parse `profiles.yaml` in Clash Verge Rev to find current UID and all local profiles.
fn parse_verge_profiles_yaml(content: &str) -> (String, Vec<(String, String, String)>) {
    let mut current_uid = String::new();
    let mut locals: Vec<(String, String, String)> = Vec::new(); // (uid, name, file)

    let mut cur_uid = String::new();
    let mut cur_type = String::new();
    let mut cur_name = String::new();
    let mut cur_file = String::new();
    let mut in_items = false;

    let flush = |uid: &mut String,
                 typ: &mut String,
                 name: &mut String,
                 file: &mut String,
                 out: &mut Vec<(String, String, String)>| {
        if (typ == "local" || typ == "remote") && !uid.is_empty() && !file.is_empty() {
            let disp = if name.is_empty() { uid.clone() } else { name.clone() };
            out.push((uid.clone(), disp, file.clone()));
        }
        uid.clear();
        typ.clear();
        name.clear();
        file.clear();
    };

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = indent_of(line);
        if ind == 0 {
            if let Some(rest) = trimmed.strip_prefix("current:") {
                current_uid = unquote_yaml_scalar(strip_inline_comment(rest));
                continue;
            }
            if trimmed == "items:" {
                in_items = true;
                continue;
            }
        }
        if !in_items {
            continue;
        }
        if ind == 0 && trimmed.starts_with("- ") {
            flush(&mut cur_uid, &mut cur_type, &mut cur_name, &mut cur_file, &mut locals);
            let after = trimmed[2..].trim();
            if let Some((k, v)) = after.split_once(':') {
                if k.trim() == "uid" {
                    cur_uid = unquote_yaml_scalar(strip_inline_comment(v));
                }
            }
            continue;
        }
        if ind == 2 {
            if let Some((k, v)) = trimmed.split_once(':') {
                let cv = unquote_yaml_scalar(strip_inline_comment(v));
                match k.trim() {
                    "uid" => cur_uid = cv,
                    "type" => cur_type = cv,
                    "name" => cur_name = cv,
                    "file" => cur_file = cv,
                    _ => {}
                }
            }
        }
    }
    flush(&mut cur_uid, &mut cur_type, &mut cur_name, &mut cur_file, &mut locals);

    (current_uid, locals)
}

pub fn inspect_clash_status(clash_cfg: &ClashSyncConfig) -> ClashStatusInfo {
    inspect_clash_status_for_vm(clash_cfg, "")
}

pub fn inspect_clash_status_for_vm(clash_cfg: &ClashSyncConfig, vm_ip: &str) -> ClashStatusInfo {
    let verge_dir = PathBuf::from(&clash_cfg.verge_dir);
    let verge_found = verge_dir.is_dir();
    let vm_ip_trimmed = vm_ip.trim();

    let pipe_name = discover_mihomo_pipe().unwrap_or_default();
    let mut mihomo_running = false;
    let mut mihomo_version = String::new();

    if !pipe_name.is_empty() || !clash_cfg.http_controller_url.trim().is_empty() {
        if let Ok(resp) = controller_request(clash_cfg, "GET", "/version", None, 3) {
            if resp.status_code == 200 {
                mihomo_running = true;
                if let Ok(v) = serde_json::from_str::<Value>(&resp.body) {
                    mihomo_version = v["version"].as_str().unwrap_or("").to_string();
                }
            }
        }
    }

    let mut active_profile_name = String::new();
    let mut active_profile_file = String::new();
    let mut local_profiles = Vec::new();
    let mut available_nodes = Vec::new();
    let mut available_node_details: Vec<ClashNodeInfo> = Vec::new();
    let mut other_profile_ip_matches: Vec<String> = Vec::new();
    let mut node_current_ip = String::new();
    let mut matched_node_in_active = false;
    let mut detected_direct_port = None;
    let mut detected_mixed_port = None;
    let mut detected_node_probe_port = None;
    let target_node = clash_cfg.node_name.trim();

    if verge_found {
        // Inspect runtime clash-verge.yaml first for authoritative active listeners & mixed-port
        let runtime_yaml = verge_dir.join("clash-verge.yaml");
        let runtime_content_opt = fs::read_to_string(&runtime_yaml).ok();
        if let Some(ref rcontent) = runtime_content_opt {
            detected_direct_port = detect_direct_listener_port(rcontent);
            detected_mixed_port = detect_mixed_port(rcontent);
            if !target_node.is_empty() {
                detected_node_probe_port = detect_listener_port_for_proxy(
                    rcontent,
                    target_node,
                    Some("azureip-guard-probe"),
                )
                .filter(|(_, _, pr)| pr == target_node)
                .map(|(p, _, _)| p);
            }
        }
        if detected_mixed_port.is_none() {
            if let Ok(cfg_yaml) = fs::read_to_string(verge_dir.join("config.yaml")) {
                detected_mixed_port = detect_mixed_port(&cfg_yaml);
            }
        }

        let profiles_yaml_path = verge_dir.join("profiles.yaml");
        if let Ok(content) = fs::read_to_string(&profiles_yaml_path) {
            let (current_uid, locals) = parse_verge_profiles_yaml(&content);
            for (uid, name, file) in locals {
                let is_current = uid == current_uid;
                let prof_path = verge_dir.join("profiles").join(&file);
                let mut has_target = false;
                let mut found_ip = String::new();

                if let Ok(pcontent) = fs::read_to_string(&prof_path) {
                    let proxies = extract_proxies_from_yaml(&pcontent);
                    if is_current {
                        active_profile_name = name.clone();
                        active_profile_file = file.clone();
                        available_nodes = proxies.iter().map(|(n, _)| n.clone()).collect();
                        available_node_details = proxies
                            .iter()
                            .map(|(n, s)| ClashNodeInfo {
                                name: n.clone(),
                                server: s.clone(),
                            })
                            .collect();
                        if detected_direct_port.is_none() {
                            detected_direct_port = detect_direct_listener_port(&pcontent);
                        }
                        if detected_mixed_port.is_none() {
                            detected_mixed_port = detect_mixed_port(&pcontent);
                        }
                        if detected_node_probe_port.is_none() && !target_node.is_empty() {
                            detected_node_probe_port = detect_listener_port_for_proxy(
                                &pcontent,
                                target_node,
                                Some("azureip-guard-probe"),
                            )
                            .filter(|(_, _, pr)| pr == target_node)
                            .map(|(p, _, _)| p);
                        }
                    } else if !vm_ip_trimmed.is_empty()
                        && proxies.iter().any(|(_, s)| s == vm_ip_trimmed)
                        && !other_profile_ip_matches.contains(&name)
                    {
                        other_profile_ip_matches.push(name.clone());
                    }

                    if !target_node.is_empty() {
                        for (pn, ps) in &proxies {
                            if pn == target_node {
                                has_target = true;
                                found_ip = ps.clone();
                                if is_current {
                                    node_current_ip = ps.clone();
                                    matched_node_in_active = true;
                                }
                                break;
                            }
                        }
                    }
                }

                local_profiles.push(ClashProfileItem {
                    uid,
                    name,
                    file,
                    is_current,
                    has_target_node: has_target,
                    node_ip: found_ip,
                });
            }
        }

        // Also inspect runtime clash-verge.yaml as fallback / authoritative live server value
        if let Some(rcontent) = runtime_content_opt {
            let proxies = extract_proxies_from_yaml(&rcontent);
            if available_nodes.is_empty() {
                available_nodes = proxies.iter().map(|(n, _)| n.clone()).collect();
                available_node_details = proxies
                    .iter()
                    .map(|(n, s)| ClashNodeInfo {
                        name: n.clone(),
                        server: s.clone(),
                    })
                    .collect();
            }
            if !target_node.is_empty() {
                for (pn, ps) in proxies {
                    if pn == target_node {
                        node_current_ip = ps;
                        matched_node_in_active = true;
                        break;
                    }
                }
            }
        }
    }

    ClashStatusInfo {
        verge_dir: clash_cfg.verge_dir.clone(),
        verge_found,
        mihomo_running,
        pipe_name,
        mihomo_version,
        active_profile_name,
        active_profile_file,
        node_name: clash_cfg.node_name.clone(),
        node_current_ip,
        matched_node_in_active,
        available_nodes,
        available_node_details,
        other_profile_ip_matches,
        local_profiles,
        detected_direct_port,
        detected_mixed_port,
        detected_node_probe_port,
    }
}

/// Match a Clash proxy node in the active profile whose `server` equals `vm_ip`.
/// Never guesses an unrelated node if no IP match exists.
pub fn match_node_by_vm_ip(clash_cfg: &ClashSyncConfig, vm_ip: &str) -> NodeMatchOutcome {
    let ip = vm_ip.trim();
    if ip.is_empty() {
        return NodeMatchOutcome {
            matched: false,
            node_name: String::new(),
            matched_count: 0,
            other_profiles: Vec::new(),
            message: "尚未获取到 VM 公网 IP，无法按 IP 匹配 Clash 节点".into(),
        };
    }

    let status = inspect_clash_status_for_vm(clash_cfg, ip);
    if !status.verge_found {
        return NodeMatchOutcome {
            matched: false,
            node_name: String::new(),
            matched_count: 0,
            other_profiles: Vec::new(),
            message: "未检测到 Clash Verge 配置目录".into(),
        };
    }

    let matches: Vec<&ClashNodeInfo> = status
        .available_node_details
        .iter()
        .filter(|n| n.server.trim() == ip)
        .collect();

    if let Some(first) = matches.first() {
        let count = matches.len();
        let msg = if count > 1 {
            format!(
                "已按 VM IP ({}) 自动匹配 Clash 节点 {}（同配置共 {} 个同 IP 节点，换 IP 时将自动联动更新）",
                ip, first.name, count
            )
        } else {
            format!("已按 VM IP ({}) 自动匹配 Clash 节点: {}", ip, first.name)
        };
        return NodeMatchOutcome {
            matched: true,
            node_name: first.name.clone(),
            matched_count: count,
            other_profiles: status.other_profile_ip_matches,
            message: msg,
        };
    }

    let msg = if !status.other_profile_ip_matches.is_empty() {
        format!(
            "当前活跃配置中未找到 IP 为 {} 的节点（但在配置「{}」中发现了匹配节点）",
            ip,
            status.other_profile_ip_matches.join("、")
        )
    } else {
        format!(
            "未在 Clash 配置中找到 IP 为 {} 的节点（若节点填的是旧 IP，请下拉选中后点同步；若未导入请先导入）",
            ip
        )
    };

    NodeMatchOutcome {
        matched: false,
        node_name: String::new(),
        matched_count: 0,
        other_profiles: status.other_profile_ip_matches,
        message: msg,
    }
}

/// Detect or inject a dedicated Clash mixed listener (`azureip-guard-probe`) pinned exclusively
/// to the configured Azure proxy node, allowing node-specific local proxy probing independent
/// of Clash's main proxy group selection.
pub fn ensure_node_probe_listener(clash_cfg: &ClashSyncConfig) -> Result<DirectPortOutcome, String> {
    let target_node = clash_cfg.node_name.trim();
    if target_node.is_empty() {
        return Err("尚未匹配或选择 Clash 目标节点，请先在「Clash」页确认目标节点".into());
    }
    let verge_dir = PathBuf::from(&clash_cfg.verge_dir);
    if !verge_dir.is_dir() {
        return Err(format!("未找到 Clash Verge 目录: {}", verge_dir.display()));
    }
    let runtime_yaml = verge_dir.join("clash-verge.yaml");
    if !runtime_yaml.is_file() {
        return Err("未找到 Clash 运行配置 clash-verge.yaml，请先启动 Clash Verge Rev".into());
    }

    let status = inspect_clash_status(clash_cfg);
    let runtime_content = fs::read_to_string(&runtime_yaml)
        .map_err(|e| format!("读取 clash-verge.yaml 失败: {}", e))?;

    // Safety check: target_node MUST exist in clash-verge.yaml proxies before injecting,
    // otherwise Mihomo will reject the reload with `proxy not found`.
    let runtime_proxies = extract_proxies_from_yaml(&runtime_content);
    if !runtime_proxies.iter().any(|(n, _)| n == target_node) {
        return Err(format!(
            "当前 Clash 运行配置中不存在节点「{}」，无法注入专用判定端口",
            target_node
        ));
    }

    // 1. Check if a listener targeting this exact node already exists and is reachable
    if let Some((existing_port, _name, existing_proxy)) =
        detect_listener_port_for_proxy(&runtime_content, target_node, Some("azureip-guard-probe"))
    {
        if existing_proxy == target_node {
            let proxy_url = format!("http://127.0.0.1:{}", existing_port);
            if is_proxy_reachable(&proxy_url) {
                return Ok(DirectPortOutcome {
                    port: existing_port,
                    proxy_url,
                    injected: false,
                    reloaded: false,
                    message: format!(
                        "已复用节点「{}」的专用判定端口 127.0.0.1:{}",
                        target_node, existing_port
                    ),
                });
            }
            if status.mihomo_running {
                let _ = reload_runtime_payload(clash_cfg, &runtime_yaml, &runtime_content);
                for _ in 0..10 {
                    if is_proxy_reachable(&proxy_url) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(150));
                }
            }
            return Ok(DirectPortOutcome {
                port: existing_port,
                proxy_url,
                injected: false,
                reloaded: status.mihomo_running,
                message: format!(
                    "已启用节点「{}」的专用判定端口 127.0.0.1:{}",
                    target_node, existing_port
                ),
            });
        }
    }

    // 2. Choose a free port (or reuse azureip-guard-probe's existing port when updating its target node)
    let mut used_ports = collect_ports_in_yaml(&runtime_content);
    if let Ok(cfg_yaml) = fs::read_to_string(verge_dir.join("config.yaml")) {
        for p in collect_ports_in_yaml(&cfg_yaml) {
            if !used_ports.contains(&p) {
                used_ports.push(p);
            }
        }
    }
    let candidate_port = choose_free_probe_port(&used_ports)
        .ok_or_else(|| "无法在本机分配空闲的节点专用判定端口".to_string())?;

    let (updated_runtime, changed_runtime, effective_port) = upsert_named_listener_in_yaml(
        &runtime_content,
        "azureip-guard-probe",
        candidate_port,
        target_node,
    );
    if changed_runtime {
        atomic_write_no_backup(&runtime_yaml, &updated_runtime)?;
    }

    // Also persist into active profile ONLY if active profile contains target_node
    if !status.active_profile_file.is_empty() {
        let active_path = verge_dir.join("profiles").join(&status.active_profile_file);
        if active_path.is_file() {
            if let Ok(pcontent) = fs::read_to_string(&active_path) {
                let p_proxies = extract_proxies_from_yaml(&pcontent);
                if p_proxies.iter().any(|(n, _)| n == target_node) {
                    let (updated_prof, changed_prof, _) = upsert_named_listener_in_yaml(
                        &pcontent,
                        "azureip-guard-probe",
                        effective_port,
                        target_node,
                    );
                    if changed_prof {
                        let _ = atomic_write_no_backup(&active_path, &updated_prof);
                    }
                }
            }
        }
    }

    let proxy_url = format!("http://127.0.0.1:{}", effective_port);
    let mut reloaded = false;
    if status.mihomo_running {
        reload_runtime_payload(clash_cfg, &runtime_yaml, &updated_runtime)?;
        reloaded = true;
        for _ in 0..12 {
            if is_proxy_reachable(&proxy_url) {
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
    }

    if reloaded && is_proxy_reachable(&proxy_url) {
        Ok(DirectPortOutcome {
            port: effective_port,
            proxy_url,
            injected: true,
            reloaded: true,
            message: format!(
                "已为节点「{}」注入专用判定端口 127.0.0.1:{} 并热重载生效",
                target_node, effective_port
            ),
        })
    } else if !status.mihomo_running {
        Ok(DirectPortOutcome {
            port: effective_port,
            proxy_url,
            injected: true,
            reloaded: false,
            message: format!(
                "已为节点「{}」写入专用判定端口 127.0.0.1:{}，启动 Clash 后生效",
                target_node, effective_port
            ),
        })
    } else {
        Err(format!(
            "已注入专用判定端口 127.0.0.1:{} 并热重载，但端口暂未响应",
            effective_port
        ))
    }
}

fn reload_runtime_payload(clash_cfg: &ClashSyncConfig, runtime_yaml: &Path, runtime_content: &str) -> Result<(), String> {
    let req_body = if !runtime_content.trim().is_empty() {
        serde_json::json!({
            "path": "",
            "payload": runtime_content
        })
        .to_string()
    } else {
        serde_json::json!({
            "path": runtime_yaml.to_string_lossy().to_string(),
            "payload": ""
        })
        .to_string()
    };
    match controller_request(clash_cfg, "PUT", "/configs?force=true", Some(&req_body), 12) {
        Ok(resp) if (200..300).contains(&resp.status_code) => Ok(()),
        Ok(resp) => Err(format!("热重载返回 HTTP {}: {}", resp.status_code, resp.body)),
        Err(e) => Err(e),
    }
}

/// Detect an existing Clash `DIRECT` listener or inject a dedicated `azureip-guard-direct` listener
/// into `clash-verge.yaml` (and the active profile for persistence) and hot-reload Mihomo.
pub fn ensure_direct_listener(clash_cfg: &ClashSyncConfig) -> Result<DirectPortOutcome, String> {
    let verge_dir = PathBuf::from(&clash_cfg.verge_dir);
    if !verge_dir.is_dir() {
        return Err(format!("未找到 Clash Verge 目录: {}", verge_dir.display()));
    }
    let status = inspect_clash_status(clash_cfg);
    let runtime_yaml = verge_dir.join("clash-verge.yaml");

    // 1. If Clash already defines a DIRECT listener, reuse it without touching user files!
    if let Some(port) = status.detected_direct_port {
        let proxy_url = format!("http://127.0.0.1:{}", port);
        if is_proxy_reachable(&proxy_url) {
            return Ok(DirectPortOutcome {
                port,
                proxy_url,
                injected: false,
                reloaded: false,
                message: format!("已自动识别现有 Clash 直连端口 127.0.0.1:{}", port),
            });
        }
        // Listener is in YAML but not active in Mihomo yet -> hot-reload runtime yaml
        if status.mihomo_running && runtime_yaml.is_file() {
            if let Ok(rcontent) = fs::read_to_string(&runtime_yaml) {
                let (effective_content, _) = if detect_direct_listener_port(&rcontent).is_some() {
                    (rcontent, false)
                } else {
                    let (updated, chg) = inject_direct_listener_in_yaml(&rcontent, port);
                    if chg {
                        let _ = atomic_write_no_backup(&runtime_yaml, &updated);
                    }
                    (updated, chg)
                };
                let reloaded = reload_runtime_payload(clash_cfg, &runtime_yaml, &effective_content).is_ok();
                if reloaded {
                    for _ in 0..10 {
                        if is_proxy_reachable(&proxy_url) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(150));
                    }
                }
                return Ok(DirectPortOutcome {
                    port,
                    proxy_url,
                    injected: false,
                    reloaded,
                    message: format!("已启用 Clash 直连端口 127.0.0.1:{}", port),
                });
            }
        }
        return Ok(DirectPortOutcome {
            port,
            proxy_url,
            injected: false,
            reloaded: false,
            message: format!("检测到配置中的直连端口 127.0.0.1:{}（请确保 Clash 内核已运行）", port),
        });
    }

    // 2. No DIRECT listener exists yet -> pick a free port and inject into runtime + active profile
    if !runtime_yaml.is_file() {
        return Err("未找到 Clash 运行配置 clash-verge.yaml，请先启动 Clash Verge Rev 并选中一个配置文件".into());
    }
    let runtime_content = fs::read_to_string(&runtime_yaml)
        .map_err(|e| format!("读取 clash-verge.yaml 失败: {}", e))?;
    let mut used_ports = collect_ports_in_yaml(&runtime_content);
    if let Ok(cfg_yaml) = fs::read_to_string(verge_dir.join("config.yaml")) {
        for p in collect_ports_in_yaml(&cfg_yaml) {
            if !used_ports.contains(&p) {
                used_ports.push(p);
            }
        }
    }

    let port = choose_free_direct_port(&used_ports)
        .ok_or_else(|| "无法在本机分配空闲的本地直连端口".to_string())?;

    let (updated_runtime, changed_runtime) = inject_direct_listener_in_yaml(&runtime_content, port);
    if changed_runtime {
        atomic_write_no_backup(&runtime_yaml, &updated_runtime)?;
    }

    // Also persist into active profile so Clash Verge preserves the DIRECT listener on restart
    if !status.active_profile_file.is_empty() {
        let active_path = verge_dir.join("profiles").join(&status.active_profile_file);
        if active_path.is_file() {
            if let Ok(pcontent) = fs::read_to_string(&active_path) {
                let (updated_prof, changed_prof) = inject_direct_listener_in_yaml(&pcontent, port);
                if changed_prof {
                    let _ = atomic_write_no_backup(&active_path, &updated_prof);
                }
            }
        }
    }

    let proxy_url = format!("http://127.0.0.1:{}", port);
    let mut reloaded = false;
    if status.mihomo_running {
        reload_runtime_payload(clash_cfg, &runtime_yaml, &updated_runtime)?;
        reloaded = true;
        for _ in 0..12 {
            if is_proxy_reachable(&proxy_url) {
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
    }

    if reloaded && is_proxy_reachable(&proxy_url) {
        Ok(DirectPortOutcome {
            port,
            proxy_url,
            injected: true,
            reloaded: true,
            message: format!("未检测到直连端口，已在 Clash 自动注入 127.0.0.1:{} 并热重载生效", port),
        })
    } else if !status.mihomo_running {
        Ok(DirectPortOutcome {
            port,
            proxy_url,
            injected: true,
            reloaded: false,
            message: format!("已向 Clash 配置写入直连端口 127.0.0.1:{}，启动 Clash 后生效", port),
        })
    } else {
        Err(format!("已注入直连端口 127.0.0.1:{} 并触发热重载，但端口暂未响应", port))
    }
}

pub fn probe_baseline(cfg: &AppConfig) -> (bool, Option<u64>, String) {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout(Duration::from_secs(6));
    let proxy_str = cfg.azure_direct_proxy.trim();
    if !proxy_str.is_empty() {
        if let Ok(proxy) = ureq::Proxy::new(proxy_str) {
            builder = builder.proxy(proxy);
        }
    }
    let agent = builder.build();
    let started = Instant::now();
    match agent.get(&cfg.baseline_url).call() {
        Ok(resp) => {
            let ms = started.elapsed().as_millis() as u64;
            let code = resp.status();
            let ok = (200..400).contains(&code);
            (ok, Some(ms), format!("国内基线正常 (HTTP {} · {}ms)", code, ms))
        }
        Err(ureq::Error::Status(code, _)) => {
            let ms = started.elapsed().as_millis() as u64;
            let ok = (200..400).contains(&code);
            (ok, Some(ms), format!("国内基线 HTTP {} · {}ms", code, ms))
        }
        Err(e) => (false, None, format!("直连基线不可达: {}", e)),
    }
}

pub fn probe_google_connectivity(cfg: &AppConfig, check_baseline_on_fail: bool) -> ProbeResult {
    let checked_at = chrono::Local::now().format("%H:%M:%S").to_string();

    let result = if cfg.probe_mode == "proxy_port" {
        probe_via_proxy_port(cfg, &checked_at)
    } else {
        probe_via_clash_node(cfg, &checked_at)
    };

    if result.ok || !check_baseline_on_fail || !cfg.baseline_check_enabled {
        return result;
    }

    let (base_ok, _base_ms, base_msg) = probe_baseline(cfg);
    let mut final_res = result;
    final_res.baseline_ok = Some(base_ok);
    if !base_ok {
        final_res.message = format!("直连基线异常（{}），暂不触发换 IP", base_msg);
    }
    final_res
}

fn probe_via_clash_node(cfg: &AppConfig, checked_at: &str) -> ProbeResult {
    let node = cfg.clash.node_name.trim();
    if node.is_empty() {
        return ProbeResult {
            ok: false,
            mode: "clash_node".into(),
            target: cfg.probe_url.clone(),
            latency_ms: None,
            status_code: None,
            baseline_ok: None,
            message: "未配置要监测的 Clash 节点名称".into(),
            checked_at: checked_at.into(),
        };
    }

    let req_path = format!(
        "/proxies/{}/delay?url={}&timeout={}",
        percent_encode(node),
        percent_encode(cfg.probe_url.trim()),
        cfg.probe_timeout_ms
    );

    let timeout_secs = (cfg.probe_timeout_ms / 1000).max(5) + 4;
    match controller_request(&cfg.clash, "GET", &req_path, None, timeout_secs) {
        Ok(resp) if resp.status_code == 200 => {
            let delay = serde_json::from_str::<Value>(&resp.body)
                .ok()
                .and_then(|v| v["delay"].as_u64());
            if let Some(ms) = delay {
                ProbeResult {
                    ok: true,
                    mode: "clash_node".into(),
                    target: format!("{} -> {}", node, cfg.probe_url),
                    latency_ms: Some(ms),
                    status_code: Some(204),
                    baseline_ok: None,
                    message: format!("Google 204 正常 · {}ms", ms),
                    checked_at: checked_at.into(),
                }
            } else {
                ProbeResult {
                    ok: false,
                    mode: "clash_node".into(),
                    target: format!("{} -> {}", node, cfg.probe_url),
                    latency_ms: None,
                    status_code: Some(resp.status_code),
                    baseline_ok: None,
                    message: format!("节点未返回有效延迟: {}", resp.body),
                    checked_at: checked_at.into(),
                }
            }
        }
        Ok(resp) => {
            let detail = serde_json::from_str::<Value>(&resp.body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_string))
                .unwrap_or(resp.body);
            ProbeResult {
                ok: false,
                mode: "clash_node".into(),
                target: format!("{} -> {}", node, cfg.probe_url),
                latency_ms: None,
                status_code: Some(resp.status_code),
                baseline_ok: None,
                message: format!("Google 204 不通 ({})", detail),
                checked_at: checked_at.into(),
            }
        }
        Err(e) => ProbeResult {
            ok: false,
            mode: "clash_node".into(),
            target: format!("{} -> {}", node, cfg.probe_url),
            latency_ms: None,
            status_code: None,
            baseline_ok: None,
            message: e,
            checked_at: checked_at.into(),
        },
    }
}

fn probe_via_proxy_port(cfg: &AppConfig, checked_at: &str) -> ProbeResult {
    let proxy_url = cfg.probe_proxy_url.trim();
    let timeout = Duration::from_millis(cfg.probe_timeout_ms.max(2000));
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout(timeout);
    if !proxy_url.is_empty() {
        match ureq::Proxy::new(proxy_url) {
            Ok(p) => builder = builder.proxy(p),
            Err(e) => {
                return ProbeResult {
                    ok: false,
                    mode: "proxy_port".into(),
                    target: cfg.probe_url.clone(),
                    latency_ms: None,
                    status_code: None,
                    baseline_ok: None,
                    message: format!("探测代理格式错误: {}", e),
                    checked_at: checked_at.into(),
                };
            }
        }
    }
    let agent = builder.build();
    let started = Instant::now();
    match agent.get(cfg.probe_url.trim()).call() {
        Ok(resp) => {
            let ms = started.elapsed().as_millis() as u64;
            let code = resp.status();
            let ok = code == 204 || (200..300).contains(&code);
            ProbeResult {
                ok,
                mode: "proxy_port".into(),
                target: cfg.probe_url.clone(),
                latency_ms: Some(ms),
                status_code: Some(code),
                baseline_ok: None,
                message: if ok {
                    format!("Google {} 正常 · {}ms", code, ms)
                } else {
                    format!("响应状态异常 HTTP {}", code)
                },
                checked_at: checked_at.into(),
            }
        }
        Err(ureq::Error::Status(code, _)) => ProbeResult {
            ok: false,
            mode: "proxy_port".into(),
            target: cfg.probe_url.clone(),
            latency_ms: None,
            status_code: Some(code),
            baseline_ok: None,
            message: format!("Google 204 返回 HTTP {}", code),
            checked_at: checked_at.into(),
        },
        Err(e) => ProbeResult {
            ok: false,
            mode: "proxy_port".into(),
            target: cfg.probe_url.clone(),
            latency_ms: None,
            status_code: None,
            baseline_ok: None,
            message: format!("代理探测失败: {}", e),
            checked_at: checked_at.into(),
        },
    }
}

#[allow(dead_code)]
pub fn sync_clash_ip(clash_cfg: &ClashSyncConfig, new_ip: &str) -> ClashSyncResult {
    sync_clash_ip_with_old(clash_cfg, new_ip, None)
}

pub fn sync_clash_ip_with_old(
    clash_cfg: &ClashSyncConfig,
    new_ip: &str,
    old_ip_hint: Option<&str>,
) -> ClashSyncResult {
    let ip = new_ip.trim();
    if ip.is_empty() {
        return ClashSyncResult {
            ok: false,
            updated_files: Vec::new(),
            reloaded: false,
            closed_connections: false,
            message: "新 IP 为空，无法同步 Clash".into(),
        };
    }

    let target_node = clash_cfg.node_name.trim();
    let valid_old_hint = old_ip_hint
        .map(str::trim)
        .filter(|s| is_valid_public_ipv4(s));
    if target_node.is_empty() && (!clash_cfg.sync_same_ip_nodes || valid_old_hint.is_none()) {
        return ClashSyncResult {
            ok: false,
            updated_files: Vec::new(),
            reloaded: false,
            closed_connections: false,
            message: "尚未匹配或选择 Clash 目标节点，已跳过同步".into(),
        };
    }

    let verge_dir = PathBuf::from(&clash_cfg.verge_dir);
    if !verge_dir.is_dir() {
        return ClashSyncResult {
            ok: false,
            updated_files: Vec::new(),
            reloaded: false,
            closed_connections: false,
            message: format!("Clash Verge 目录不存在: {}", verge_dir.display()),
        };
    }

    let status = inspect_clash_status(clash_cfg);
    // Determine effective old public IPv4 for sibling same-IP matching
    let sibling_ip_opt: Option<String> = if clash_cfg.sync_same_ip_nodes {
        valid_old_hint
            .map(str::to_string)
            .or_else(|| {
                if is_valid_public_ipv4(&status.node_current_ip) {
                    Some(status.node_current_ip.clone())
                } else {
                    None
                }
            })
    } else {
        None
    };

    let mut targets: Vec<(String, PathBuf)> = Vec::new();
    for prof in &status.local_profiles {
        let prof_path = verge_dir.join("profiles").join(&prof.file);
        let has_sibling_ip = if !prof.has_target_node {
            if let Some(ref sip) = sibling_ip_opt {
                fs::read_to_string(&prof_path)
                    .ok()
                    .map(|c| extract_proxies_from_yaml(&c).iter().any(|(_, s)| s == sip))
                    .unwrap_or(false)
            } else {
                false
            }
        } else {
            false
        };
        if !prof.has_target_node && !has_sibling_ip {
            continue;
        }
        if prof.is_current || clash_cfg.sync_extra_profiles {
            targets.push((format!("{} ({})", prof.name, prof.file), prof_path));
        }
    }

    let runtime_yaml = verge_dir.join("clash-verge.yaml");
    if runtime_yaml.is_file() {
        targets.push(("clash-verge.yaml".into(), runtime_yaml.clone()));
    }

    if targets.is_empty() {
        return ClashSyncResult {
            ok: false,
            updated_files: Vec::new(),
            reloaded: false,
            closed_connections: false,
            message: format!("未在 Clash 本地配置中找到节点 {}", target_node),
        };
    }

    let mut updated_files = Vec::new();
    let mut all_updated_nodes: Vec<String> = Vec::new();
    let mut errors = Vec::new();

    for (label, path) in &targets {
        match fs::read_to_string(path) {
            Ok(content) => match replace_nodes_server_in_yaml(
                &content,
                target_node,
                sibling_ip_opt.as_deref(),
                ip,
            ) {
                Ok((new_content, _old, names, changed)) => {
                    if changed {
                        if let Err(e) = atomic_write_no_backup(path, &new_content) {
                            errors.push(format!("{}: {}", label, e));
                            continue;
                        }
                    }
                    updated_files.push(label.clone());
                    for n in names {
                        if !all_updated_nodes.contains(&n) {
                            all_updated_nodes.push(n);
                        }
                    }
                }
                Err(e) => {
                    // Only report error for active profile or runtime yaml
                    if label == "clash-verge.yaml" || label.contains(&status.active_profile_file) {
                        errors.push(format!("{}: {}", label, e));
                    }
                }
            },
            Err(e) => errors.push(format!("读取 {} 失败: {}", label, e)),
        }
    }

    if updated_files.is_empty() {
        return ClashSyncResult {
            ok: false,
            updated_files,
            reloaded: false,
            closed_connections: false,
            message: format!("未成功更新任何配置: {}", errors.join("; ")),
        };
    }

    // Trigger Mihomo hot-reload via named pipe / HTTP controller.
    let mut reloaded = false;
    let mut reload_err = String::new();
    if runtime_yaml.is_file() {
        let runtime_content = fs::read_to_string(&runtime_yaml).unwrap_or_default();
        match reload_runtime_payload(clash_cfg, &runtime_yaml, &runtime_content) {
            Ok(()) => reloaded = true,
            Err(e) => reload_err = e,
        }
    }

    let mut closed_connections = false;
    if reloaded && clash_cfg.close_stale_connections {
        // Selectively close only connections routed through the replaced node(s),
        // avoiding disruption to DIRECT / other proxy sessions.
        if all_updated_nodes.is_empty() && !target_node.is_empty() {
            all_updated_nodes.push(target_node.to_string());
        }
        if let Ok(resp) = controller_request(clash_cfg, "GET", "/connections", None, 5) {
            if resp.status_code == 200 {
                if let Ok(v) = serde_json::from_str::<Value>(&resp.body) {
                    if let Some(conns) = v["connections"].as_array() {
                        let mut any_closed = false;
                        for conn in conns {
                            let uses_node = conn["chains"]
                                .as_array()
                                .map(|arr| {
                                    arr.iter().any(|c| {
                                        c.as_str()
                                            .map(|s| all_updated_nodes.iter().any(|n| n == s))
                                            .unwrap_or(false)
                                    })
                                })
                                .unwrap_or(false);
                            if uses_node {
                                if let Some(id) = conn["id"].as_str() {
                                    let path = format!("/connections/{}", percent_encode(id));
                                    if let Ok(dr) = controller_request(clash_cfg, "DELETE", &path, None, 3) {
                                        if (200..300).contains(&dr.status_code) {
                                            any_closed = true;
                                        }
                                    }
                                }
                            }
                        }
                        closed_connections = any_closed;
                    }
                }
            }
        }
    }

    let nodes_desc = if all_updated_nodes.len() > 1 {
        format!("{} 个同 IP 节点: {}", all_updated_nodes.len(), all_updated_nodes.join("、"))
    } else if let Some(first) = all_updated_nodes.first() {
        first.clone()
    } else {
        target_node.to_string()
    };

    let ok = errors.is_empty() && reloaded;
    let msg = if ok {
        format!(
            "已更新 {} 个配置并热重载 Clash ({} -> {})",
            updated_files.len(),
            nodes_desc,
            ip
        )
    } else if !reloaded {
        format!(
            "已写入 {} 个配置文件，但热重载失败: {}",
            updated_files.len(),
            reload_err
        )
    } else {
        format!("部分成功，存在警告: {}", errors.join("; "))
    };

    ClashSyncResult {
        ok,
        updated_files,
        reloaded,
        closed_connections,
        message: msg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_replace_node_server_preserves_other_nodes_and_comments() {
        let sample = "# header\r\nproxies:\r\n  - name: Azure-Node\r\n    type: vless\r\n    server: 203.0.113.10 # azure\r\n    port: 443\r\n\r\n  - name: Backup-Node\r\n    type: vless\r\n    server: 198.51.100.20\r\n    port: 30033\r\n";
        let (out, old, changed) =
            replace_node_server_in_yaml(sample, "Azure-Node", "203.0.113.99").unwrap();
        assert_eq!(old, "203.0.113.10");
        assert!(changed);
        assert!(out.contains("server: 203.0.113.99 # azure\r\n"));
        assert!(out.contains("server: 198.51.100.20\r\n"));
        assert!(out.starts_with("# header\r\n"));
    }

    #[test]
    fn test_replace_node_server_no_indent_dash() {
        let sample = "proxies:\n- name: Azure-Node\n  type: vless\n  server: 203.0.113.1\n  port: 443\n- name: Other\n  server: 198.51.100.1\n";
        let (out, old, changed) =
            replace_node_server_in_yaml(sample, "Azure-Node", "203.0.113.2").unwrap();
        assert_eq!(old, "203.0.113.1");
        assert!(changed);
        assert!(out.contains("  server: 203.0.113.2\n"));
        assert!(out.contains("  server: 198.51.100.1\n"));
    }

    #[test]
    fn test_inject_direct_listener_when_missing_or_existing() {
        // Case 1: No listeners block at all
        let base = "mixed-port: 7897\nmode: rule\nproxies: []\n";
        let (out1, chg1) = inject_direct_listener_in_yaml(base, 7889);
        assert!(chg1);
        assert_eq!(detect_direct_listener_port(&out1), Some(7889));
        // Idempotent second call must not duplicate
        let (out1_again, chg1_again) = inject_direct_listener_in_yaml(&out1, 17889);
        assert!(!chg1_again);
        assert_eq!(out1_again, out1);

        // Case 2: Existing non-DIRECT listeners block (preserves existing entries & indentation)
        let with_other = "mixed-port: 7897\r\nlisteners:\r\n  - name: ai-in\r\n    type: mixed\r\n    listen: 127.0.0.1\r\n    port: 7888\r\n    proxy: AI_GROUP\r\nproxies: []\r\n";
        let (out2, chg2) = inject_direct_listener_in_yaml(with_other, 17889);
        assert!(chg2);
        assert!(out2.contains("name: ai-in"));
        assert!(out2.contains("  - name: azureip-guard-direct\r\n"));
        assert_eq!(detect_direct_listener_port(&out2), Some(17889));
        assert!(out2.contains("\r\nproxies: []\r\n"));

        // Case 3: Inline empty `listeners: []`
        let empty_arr = "mixed-port: 7897\nlisteners: []\nproxies: []\n";
        let (out3, chg3) = inject_direct_listener_in_yaml(empty_arr, 7889);
        assert!(chg3);
        assert_eq!(detect_direct_listener_port(&out3), Some(7889));
        assert!(!out3.contains("listeners: []"));

        // Case 4: Already has DIRECT listener -> untouched
        let has_dir = "listeners:\n- name: DIRECT\n  type: mixed\n  port: 7889\n  proxy: DIRECT\n";
        let (out4, chg4) = inject_direct_listener_in_yaml(has_dir, 17889);
        assert!(!chg4);
        assert_eq!(out4, has_dir);
    }

    #[test]
    fn test_replace_same_ip_sibling_nodes_preserves_other_ips() {
        let sample = "proxies:\n  - name: JP-VLESS\n    type: vless\n    server: 203.0.113.10\n    port: 443\n  - name: JP-Hy2\n    type: hysteria2\n    server: 203.0.113.10\n    port: 8443\n  - name: Other-IP\n    type: ss\n    server: 198.51.100.20\n    port: 8388\n  - name: Domain-Node\n    type: vless\n    server: example.com\n    port: 443\n";
        let (out, old, names, changed) =
            replace_nodes_server_in_yaml(sample, "JP-VLESS", Some("203.0.113.10"), "203.0.113.99")
                .unwrap();
        assert_eq!(old, "203.0.113.10");
        assert!(changed);
        assert_eq!(names, vec!["JP-VLESS".to_string(), "JP-Hy2".to_string()]);
        assert_eq!(out.matches("server: 203.0.113.99").count(), 2);
        assert!(out.contains("server: 198.51.100.20"));
        assert!(out.contains("server: example.com"));
    }

    #[test]
    fn test_upsert_node_probe_listener_creates_and_updates_in_place() {
        let base = "mixed-port: 7897\nlisteners:\n- name: azureip-guard-direct\n  type: mixed\n  listen: 127.0.0.1\n  port: 7889\n  proxy: DIRECT\nproxies: []\n";
        let (out1, chg1, p1) =
            upsert_named_listener_in_yaml(base, "azureip-guard-probe", 17888, "JP-VLESS");
        assert!(chg1);
        assert_eq!(p1, 17888);
        assert_eq!(
            detect_listener_port_for_proxy(&out1, "JP-VLESS", Some("azureip-guard-probe")),
            Some((17888, "azureip-guard-probe".into(), "JP-VLESS".into()))
        );

        // Idempotent when same node
        let (out_same, chg_same, p_same) =
            upsert_named_listener_in_yaml(&out1, "azureip-guard-probe", 17894, "JP-VLESS");
        assert!(!chg_same);
        assert_eq!(p_same, 17888);
        assert_eq!(out_same, out1);

        // Node name changes -> updates `proxy:` in-place keeping port 17888 with zero duplicate listener
        let (out2, chg2, p2) =
            upsert_named_listener_in_yaml(&out1, "azureip-guard-probe", 17894, "JP-Hy2");
        assert!(chg2);
        assert_eq!(p2, 17888);
        assert_eq!(out2.matches("name: azureip-guard-probe").count(), 1);
        assert_eq!(
            detect_listener_port_for_proxy(&out2, "JP-Hy2", Some("azureip-guard-probe")),
            Some((17888, "azureip-guard-probe".into(), "JP-Hy2".into()))
        );
    }

    #[test]
    #[ignore]
    fn live_verify_clash_verge_probe_and_baseline() {
        let mut cfg = AppConfig::default();
        let init_status = inspect_clash_status(&cfg.clash);
        if let Some(dp) = init_status.detected_direct_port {
            cfg.azure_direct_proxy = format!("http://127.0.0.1:{}", dp);
        }
        if cfg.clash.node_name.is_empty() {
            cfg.clash.node_name = init_status
                .available_nodes
                .iter()
                .find(|n| n.to_ascii_lowercase().contains("azure"))
                .or_else(|| init_status.available_nodes.first())
                .cloned()
                .unwrap_or_default();
        }
        let status = inspect_clash_status(&cfg.clash);
        println!("CLASH STATUS: {:#?}", status);
        assert!(status.verge_found, "Clash Verge dir should exist");
        assert!(status.mihomo_running, "Mihomo pipe should respond to /version");
        assert!(!status.node_current_ip.is_empty(), "Azure node IP should be extracted");
        assert_eq!(status.detected_direct_port, Some(7889));

        let (base_ok, base_ms, base_msg) = probe_baseline(&cfg);
        println!("BASELINE: ok={} ms={:?} msg={}", base_ok, base_ms, base_msg);
        assert!(base_ok, "Direct baseline via 127.0.0.1:7889 should succeed");

        let probe = probe_google_connectivity(&cfg, true);
        println!("GOOGLE 204 PROBE: {:#?}", probe);
        assert!(probe.ok, "Google 204 via Clash node should succeed");

        // No-op reload verification using the exact existing IP (does not alter IP on disk)
        let mut sync_cfg = cfg.clash.clone();
        sync_cfg.sync_extra_profiles = false;
        sync_cfg.close_stale_connections = false;
        let sync = sync_clash_ip(&sync_cfg, &status.node_current_ip);
        println!("NO-OP RELOAD: {:#?}", sync);
        assert!(sync.ok && sync.reloaded, "Mihomo named pipe reload should succeed");

        // Re-verify pipe & node still alive after reload
        let probe_after = probe_google_connectivity(&cfg, false);
        println!("POST-RELOAD PROBE: {:#?}", probe_after);
        assert!(probe_after.ok, "Google 204 after reload should still succeed");
    }
}
