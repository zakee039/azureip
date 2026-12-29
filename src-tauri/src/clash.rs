use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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
    pub available_nodes: Vec<String>,
    pub local_profiles: Vec<ClashProfileItem>,
    pub detected_direct_port: Option<u16>,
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
fn detect_direct_listener_port(content: &str) -> Option<u16> {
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
            if trimmed == "listeners:" {
                in_listeners = true;
                listeners_indent = ind;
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

/// Replace `server:` for `target_node` inside `proxies:` while preserving comments, indentation, and line endings.
/// Returns `Ok((updated_content, old_ip, changed))`.
pub fn replace_node_server_in_yaml(
    content: &str,
    target_node: &str,
    new_ip: &str,
) -> Result<(String, String, bool), String> {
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

    let mut found_node = false;
    let mut old_ip = String::new();
    let mut changed = false;

    for (start, end) in items {
        let first_trimmed = lines[start].trim();
        let after_dash = first_trimmed.trim_start_matches('-').trim();

        // Inline flow format: - { name: Azure-Node, server: 203.0.113.10, ... }
        if after_dash.starts_with('{') && after_dash.ends_with('}') {
            let inner = &after_dash[1..after_dash.len() - 1];
            let mut matched_name = false;
            let mut cur_srv = String::new();
            for part in inner.split(',') {
                if let Some((k, v)) = part.split_once(':') {
                    match k.trim() {
                        "name" => {
                            if unquote_yaml_scalar(v) == target_node {
                                matched_name = true;
                            }
                        }
                        "server" => cur_srv = unquote_yaml_scalar(v),
                        _ => {}
                    }
                }
            }
            if matched_name {
                found_node = true;
                old_ip = cur_srv.clone();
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
                break;
            }
            continue;
        }

        // Standard multi-line YAML proxy block
        let mut matched_name = false;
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
                    let parsed = unquote_yaml_scalar(strip_inline_comment(v));
                    if parsed == target_node {
                        matched_name = true;
                    }
                } else if key == "server" && server_line_idx.is_none() {
                    server_line_idx = Some(idx);
                }
            }
        }

        if matched_name {
            found_node = true;
            if let Some(sidx) = server_line_idx {
                let line = &lines[sidx];
                if let Some(colon_pos) = line.find("server:") {
                    let val_start = colon_pos + "server:".len();
                    let rest = &line[val_start..];
                    let clean_part = strip_inline_comment(rest);
                    let comment_part = &rest[clean_part.len()..];
                    let cur_val = unquote_yaml_scalar(clean_part);
                    old_ip = cur_val.clone();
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
            } else {
                return Err(format!("节点 {} 缺少 server 字段", target_node));
            }
            break;
        }
    }

    if !found_node {
        return Err(format!("未在配置中找到节点 {}", target_node));
    }

    let mut out = lines.join(eol);
    if has_trailing_nl {
        out.push_str(eol);
    }
    Ok((out, old_ip, changed))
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
        if typ == "local" && !uid.is_empty() && !file.is_empty() {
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
    let verge_dir = PathBuf::from(&clash_cfg.verge_dir);
    let verge_found = verge_dir.is_dir();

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
    let mut node_current_ip = String::new();
    let mut detected_direct_port = None;

    if verge_found {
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
                        detected_direct_port = detect_direct_listener_port(&pcontent);
                    }
                    for (pn, ps) in &proxies {
                        if pn == &clash_cfg.node_name {
                            has_target = true;
                            found_ip = ps.clone();
                            if is_current {
                                node_current_ip = ps.clone();
                            }
                            break;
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
        let runtime_yaml = verge_dir.join("clash-verge.yaml");
        if let Ok(rcontent) = fs::read_to_string(&runtime_yaml) {
            let proxies = extract_proxies_from_yaml(&rcontent);
            if available_nodes.is_empty() {
                available_nodes = proxies.iter().map(|(n, _)| n.clone()).collect();
            }
            if detected_direct_port.is_none() {
                detected_direct_port = detect_direct_listener_port(&rcontent);
            }
            for (pn, ps) in proxies {
                if pn == clash_cfg.node_name {
                    node_current_ip = ps;
                    break;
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
        available_nodes,
        local_profiles,
        detected_direct_port,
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
        Err(e) => (false, None, format!("校园网/直连不可达: {}", e)),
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
        final_res.message = format!("校园网直连异常（{}），暂不判定 IP 被封", base_msg);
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

pub fn sync_clash_ip(clash_cfg: &ClashSyncConfig, new_ip: &str) -> ClashSyncResult {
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
    let mut targets: Vec<(String, PathBuf)> = Vec::new();

    for prof in &status.local_profiles {
        if !prof.has_target_node {
            continue;
        }
        if prof.is_current || clash_cfg.sync_extra_profiles {
            targets.push((
                format!("{} ({})", prof.name, prof.file),
                verge_dir.join("profiles").join(&prof.file),
            ));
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
            message: format!("未在 Clash 本地配置中找到节点 {}", clash_cfg.node_name),
        };
    }

    let mut updated_files = Vec::new();
    let mut errors = Vec::new();

    for (label, path) in &targets {
        match fs::read_to_string(path) {
            Ok(content) => match replace_node_server_in_yaml(&content, &clash_cfg.node_name, ip) {
                Ok((new_content, _old, changed)) => {
                    if changed {
                        if let Err(e) = atomic_write_no_backup(path, &new_content) {
                            errors.push(format!("{}: {}", label, e));
                            continue;
                        }
                    }
                    updated_files.push(label.clone());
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
    // Use inline `payload` first because Clash Verge Rev Service Mode restricts `path`
    // to SYSTEM-owned ProgramData SAFE_PATHS. Fall back to `path` if needed.
    let mut reloaded = false;
    let mut reload_err = String::new();
    if runtime_yaml.is_file() {
        let runtime_content = fs::read_to_string(&runtime_yaml).unwrap_or_default();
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
            Ok(resp) if (200..300).contains(&resp.status_code) => {
                reloaded = true;
            }
            Ok(resp) => {
                reload_err = format!("热重载返回 HTTP {}: {}", resp.status_code, resp.body);
            }
            Err(e) => {
                reload_err = e;
            }
        }
    }

    let mut closed_connections = false;
    if reloaded && clash_cfg.close_stale_connections {
        // Selectively close only connections routed through the replaced node,
        // avoiding disruption to DIRECT / campus / other proxy sessions.
        if let Ok(resp) = controller_request(clash_cfg, "GET", "/connections", None, 5) {
            if resp.status_code == 200 {
                if let Ok(v) = serde_json::from_str::<Value>(&resp.body) {
                    if let Some(conns) = v["connections"].as_array() {
                        let mut any_closed = false;
                        for conn in conns {
                            let uses_node = conn["chains"]
                                .as_array()
                                .map(|arr| {
                                    arr.iter()
                                        .any(|c| c.as_str() == Some(clash_cfg.node_name.as_str()))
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

    let ok = errors.is_empty() && reloaded;
    let msg = if ok {
        format!(
            "已更新 {} 个配置并热重载 Clash ({} -> {})",
            updated_files.len(),
            clash_cfg.node_name,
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
    #[ignore]
    fn live_verify_clash_verge_probe_and_baseline() {
        let mut cfg = AppConfig::default();
        let init_status = inspect_clash_status(&cfg.clash);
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
