use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::config::CREATE_NO_WINDOW;

const GUARD_RELEASES_API: &str =
    "https://api.github.com/repos/zakee039/azureip/releases/latest";
const GUARD_RELEASES_PAGE: &str = "https://github.com/zakee039/azureip/releases";

const AZ_CLI_RELEASES_API: &str =
    "https://api.github.com/repos/Azure/azure-cli/releases/latest";
const AZ_CLI_RELEASES_PAGE: &str = "https://github.com/Azure/azure-cli/releases";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub can_auto_update: bool,
    pub release_url: String,
    pub download_url: String,
    pub sha256_url: String,
    pub release_notes: String,
    pub message: String,
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub fn parse_semver(raw: &str) -> Vec<u64> {
    let cleaned = raw
        .trim()
        .trim_start_matches("azure-cli-")
        .trim_start_matches(['v', 'V']);
    let main_part = cleaned.split(['-', '+']).next().unwrap_or(cleaned);
    main_part
        .split('.')
        .map(|seg| {
            seg.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let a = parse_semver(latest);
    let b = parse_semver(current);
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = *a.get(i).unwrap_or(&0);
        let bv = *b.get(i).unwrap_or(&0);
        if av != bv {
            return av > bv;
        }
    }
    false
}

fn build_http_agent(proxy_url: &str, connect_secs: u64, total_secs: u64) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(connect_secs))
        .timeout(Duration::from_secs(total_secs));
    let trimmed = proxy_url.trim();
    if !trimmed.is_empty() {
        let proxy = ureq::Proxy::new(trimmed).map_err(|e| format!("代理配置无效: {}", e))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder.build())
}

/// Try fetching URL using proxy candidates in order (e.g. proxy port -> direct port -> system direct).
fn http_get_with_fallback(
    url: &str,
    proxies: &[&str],
    accept: &str,
    connect_secs: u64,
    total_secs: u64,
) -> Result<ureq::Response, String> {
    let mut tried: Vec<String> = Vec::new();
    let mut last_err = String::new();

    for &raw_p in proxies {
        let p = raw_p.trim().to_string();
        if tried.contains(&p) {
            continue;
        }
        tried.push(p.clone());

        let agent = match build_http_agent(&p, connect_secs, total_secs) {
            Ok(a) => a,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let mut req = agent.get(url).set("User-Agent", "AzureIP-Guard");
        if !accept.is_empty() {
            req = req.set("Accept", accept);
        }
        match req.call() {
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(404, _)) => {
                return Err("HTTP 404".into());
            }
            Err(e) => {
                last_err = format!("{}", e);
            }
        }
    }

    Err(if last_err.is_empty() {
        "请求失败".into()
    } else {
        last_err
    })
}

pub fn check_guard_updates(proxy_port: &str, direct_proxy: &str) -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let candidates = [proxy_port, direct_proxy, ""];

    let resp = match http_get_with_fallback(
        GUARD_RELEASES_API,
        &candidates,
        "application/vnd.github+json",
        6,
        12,
    ) {
        Ok(r) => r,
        Err(e) if e == "HTTP 404" => {
            return Ok(UpdateCheckResult {
                current_version: current.clone(),
                latest_version: current.clone(),
                update_available: false,
                can_auto_update: false,
                release_url: GUARD_RELEASES_PAGE.into(),
                download_url: String::new(),
                sha256_url: String::new(),
                release_notes: String::new(),
                message: format!("仓库暂未发布 Release（当前 v{}）", current),
            });
        }
        Err(e) => return Err(format!("检查 Guard 更新失败: {}", e)),
    };

    let body: Value = resp
        .into_json()
        .map_err(|e| format!("解析 Guard 发布信息失败: {}", e))?;

    let raw_tag = body["tag_name"].as_str().unwrap_or("").trim();
    let latest = raw_tag.trim_start_matches(['v', 'V']).to_string();
    if latest.is_empty() {
        return Err("未能获取 Guard 最新版本号".into());
    }

    let assets = body["assets"].as_array();
    let download_url = assets
        .and_then(|arr| {
            arr.iter()
                .find(|a| {
                    a["name"]
                        .as_str()
                        .map(|n| n.eq_ignore_ascii_case("azureip-guard.exe"))
                        .unwrap_or(false)
                })
                .or_else(|| {
                    arr.iter().find(|a| {
                        a["name"]
                            .as_str()
                            .map(|n| {
                                let lo = n.to_ascii_lowercase();
                                lo.ends_with(".exe") && !lo.contains("setup")
                            })
                            .unwrap_or(false)
                    })
                })
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .unwrap_or("")
        .to_string();

    let sha256_url = assets
        .and_then(|arr| {
            arr.iter()
                .find(|a| {
                    a["name"]
                        .as_str()
                        .map(|n| {
                            let lo = n.to_ascii_lowercase();
                            lo == "sha256sums.txt" || lo.ends_with(".sha256")
                        })
                        .unwrap_or(false)
                })
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .unwrap_or("")
        .to_string();

    let release_url = body["html_url"]
        .as_str()
        .unwrap_or(GUARD_RELEASES_PAGE)
        .to_string();

    let release_notes = body["body"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(700)
        .collect::<String>();

    let update_available = is_newer_version(&latest, &current);
    let can_auto_update = update_available && !download_url.is_empty();
    let message = if update_available {
        format!("发现新版本 v{}（当前 v{}）", latest, current)
    } else if parse_semver(&current) > parse_semver(&latest) {
        format!("当前 v{} 高于最新 Release v{}", current, latest)
    } else {
        format!("AzureIP Guard 已是最新版本 v{}", current)
    };

    Ok(UpdateCheckResult {
        current_version: current,
        latest_version: latest,
        update_available,
        can_auto_update,
        release_url,
        download_url,
        sha256_url,
        release_notes,
        message,
    })
}

pub fn check_az_cli_updates(
    installed: bool,
    current_version: &str,
    proxy_port: &str,
    direct_proxy: &str,
) -> Result<UpdateCheckResult, String> {
    let cur = if installed && !current_version.trim().is_empty() {
        current_version.trim().to_string()
    } else {
        "未安装".to_string()
    };

    let candidates = [proxy_port, direct_proxy, ""];
    let resp = http_get_with_fallback(
        AZ_CLI_RELEASES_API,
        &candidates,
        "application/vnd.github+json",
        6,
        12,
    )
    .map_err(|e| format!("检查 Azure CLI 更新失败: {}", e))?;

    let body: Value = resp
        .into_json()
        .map_err(|e| format!("解析 Azure CLI 发布信息失败: {}", e))?;

    let raw_tag = body["tag_name"].as_str().unwrap_or("").trim();
    let latest = raw_tag
        .trim_start_matches("azure-cli-")
        .trim_start_matches(['v', 'V'])
        .to_string();
    if latest.is_empty() {
        return Err("未能获取 Azure CLI 最新版本号".into());
    }

    let release_url = body["html_url"]
        .as_str()
        .unwrap_or(AZ_CLI_RELEASES_PAGE)
        .to_string();
    let release_notes = body["body"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect::<String>();

    let update_available = !installed || is_newer_version(&latest, &cur);
    let message = if !installed {
        format!("Azure CLI 未安装（官方最新 v{}）", latest)
    } else if update_available {
        format!("发现 Azure CLI 新版本 v{}（当前 v{}）", latest, cur)
    } else {
        format!("Azure CLI 已是最新版本 v{}", cur)
    };

    Ok(UpdateCheckResult {
        current_version: cur,
        latest_version: latest,
        update_available,
        can_auto_update: update_available,
        release_url,
        download_url: String::new(),
        sha256_url: String::new(),
        release_notes,
        message,
    })
}

/// Extract the exact 64-hex SHA256 for `target_filename` from SHA256SUMS.txt or single-line .sha256 content.
pub fn extract_expected_sha256(content: &str, target_filename: &str) -> Option<String> {
    let target_lo = target_filename.to_ascii_lowercase();
    let mut fallback: Option<String> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let hash = trimmed
            .split_whitespace()
            .find(|tok| tok.len() == 64 && tok.chars().all(|c| c.is_ascii_hexdigit()));
        let Some(h) = hash else {
            continue;
        };
        if trimmed.to_ascii_lowercase().contains(&target_lo) {
            return Some(h.to_ascii_uppercase());
        }
        if fallback.is_none() {
            fallback = Some(h.to_ascii_uppercase());
        }
    }

    // Only use fallback if the file had a single hash line (e.g. standalone `.sha256`)
    let hash_lines = content
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .any(|tok| tok.len() == 64 && tok.chars().all(|c| c.is_ascii_hexdigit()))
        })
        .count();
    if hash_lines == 1 {
        fallback
    } else {
        None
    }
}

fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let script = format!(
        "(Get-FileHash -LiteralPath {} -Algorithm SHA256).Hash",
        ps_quote(&path.to_string_lossy())
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("无法计算 SHA256: {}", e))?;
    if !out.status.success() {
        return Err("计算下载文件 SHA256 失败".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_uppercase())
}

pub fn download_and_prepare_guard_update(
    download_url: &str,
    sha256_url: &str,
    proxy_port: &str,
    direct_proxy: &str,
) -> Result<String, String> {
    let dl = download_url.trim();
    if !dl.starts_with("https://") {
        return Err("更新下载地址必须为 HTTPS 链接".into());
    }

    let current_exe =
        std::env::current_exe().map_err(|e| format!("获取当前程序路径失败: {}", e))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序目录".to_string())?;

    // Verify write permission before downloading
    let probe_path = exe_dir.join(format!(".guard-write-test-{}.tmp", std::process::id()));
    fs::write(&probe_path, b"ok")
        .map_err(|e| format!("当前目录无写入权限，无法原地覆盖更新: {}", e))?;
    let _ = fs::remove_file(&probe_path);

    let new_exe_path = current_exe.with_extension("exe.new");
    let _ = fs::remove_file(&new_exe_path);

    let candidates = [proxy_port, direct_proxy, ""];
    let resp = http_get_with_fallback(dl, &candidates, "", 15, 180)
        .map_err(|e| format!("下载更新失败: {}", e))?;

    let mut reader = resp.into_reader();
    let mut file = fs::File::create(&new_exe_path)
        .map_err(|e| format!("创建临时更新文件失败: {}", e))?;
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    let mut magic = [0u8; 2];
    let mut magic_len = 0usize;

    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&new_exe_path);
            format!("读取更新数据流失败: {}", e)
        })?;
        if n == 0 {
            break;
        }
        if magic_len < 2 {
            let take = (2 - magic_len).min(n);
            magic[magic_len..magic_len + take].copy_from_slice(&buf[..take]);
            magic_len += take;
        }
        total += n as u64;
        if total > 120 * 1024 * 1024 {
            drop(file);
            let _ = fs::remove_file(&new_exe_path);
            return Err("下载文件超过大小限制，已中止更新".into());
        }
        file.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(&new_exe_path);
            format!("写入更新文件失败: {}", e)
        })?;
    }
    drop(file);

    if total < 1024 * 1024 || &magic != b"MZ" {
        let _ = fs::remove_file(&new_exe_path);
        return Err("下载的文件不是有效的 Windows 可执行程序（请检查代理或网络）".into());
    }

    // Verify SHA256 against SHA256SUMS.txt / .sha256 asset if available
    let sha_u = sha256_url.trim();
    if sha_u.starts_with("https://") {
        if let Ok(r) = http_get_with_fallback(sha_u, &candidates, "", 10, 20) {
            if let Ok(txt) = r.into_string() {
                if let Some(expected) = extract_expected_sha256(&txt, "azureip-guard.exe") {
                    let actual = compute_file_sha256(&new_exe_path)?;
                    if !actual.eq_ignore_ascii_case(&expected) {
                        let _ = fs::remove_file(&new_exe_path);
                        return Err("下载文件 SHA256 校验不匹配，已中止更新".into());
                    }
                }
            }
        }
    }

    // Spawn detached PowerShell script to wait for exit, swap exe atomically, and relaunch
    let pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("azureip-guard-selfupdate-{}.ps1", pid));
    let target_q = ps_quote(&current_exe.to_string_lossy());
    let new_q = ps_quote(&new_exe_path.to_string_lossy());
    let bak_q = ps_quote(&current_exe.with_extension("exe.bak").to_string_lossy());
    let script_body = format!(
        "\u{FEFF}$ErrorActionPreference = 'Stop'\r\n\
         $targetPid = {pid}\r\n\
         $target = {target_q}\r\n\
         $workDir = Split-Path -Parent $target\r\n\
         $newFile = {new_q}\r\n\
         $bakFile = {bak_q}\r\n\
         for ($i = 0; $i -lt 100; $i++) {{\r\n\
           if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}\r\n\
           Start-Sleep -Milliseconds 200\r\n\
         }}\r\n\
         Start-Sleep -Milliseconds 300\r\n\
         $replaced = $false\r\n\
         for ($i = 0; $i -lt 25; $i++) {{\r\n\
           try {{\r\n\
             if (Test-Path -LiteralPath $bakFile) {{ Remove-Item -LiteralPath $bakFile -Force -ErrorAction SilentlyContinue }}\r\n\
             if (Test-Path -LiteralPath $target) {{ Move-Item -LiteralPath $target -Destination $bakFile -Force }}\r\n\
             Move-Item -LiteralPath $newFile -Destination $target -Force\r\n\
             Remove-Item -LiteralPath $bakFile -Force -ErrorAction SilentlyContinue\r\n\
             $replaced = $true\r\n\
             break\r\n\
           }} catch {{\r\n\
             if ((Test-Path -LiteralPath $bakFile) -and (-not (Test-Path -LiteralPath $target))) {{\r\n\
               Move-Item -LiteralPath $bakFile -Destination $target -Force -ErrorAction SilentlyContinue\r\n\
             }}\r\n\
             Start-Sleep -Milliseconds 250\r\n\
           }}\r\n\
         }}\r\n\
         if ($replaced) {{\r\n\
           Start-Process -FilePath $target -WorkingDirectory $workDir\r\n\
         }}\r\n\
         Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue\r\n"
    );

    fs::write(&script_path, script_body).map_err(|e| format!("写入更新脚本失败: {}", e))?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_file(&script_path);
            let _ = fs::remove_file(&new_exe_path);
            format!("启动自更新脚本失败: {}", e)
        })?;

    Ok("下载并校验完成，正在覆盖程序并自动重启...".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_compare() {
        assert!(is_newer_version("0.1.2", "0.1.1"));
        assert!(is_newer_version("azure-cli-2.95.0", "2.94.1"));
        assert!(!is_newer_version("v0.1.0", "0.1.1"));
        assert!(!is_newer_version("2.94.1", "2.94.1"));
    }

    #[test]
    fn test_extract_expected_sha256_multi_asset() {
        let h1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let h2 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sums = format!(
            "{}  AzureIP Guard_0.1.0_x64-setup.exe\r\n{}  azureip-guard.exe\r\n",
            h1, h2
        );
        assert_eq!(
            extract_expected_sha256(&sums, "azureip-guard.exe").as_deref(),
            Some("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB")
        );
    }

    #[test]
    #[ignore]
    fn live_verify_dual_update_checks() {
        let guard = check_guard_updates("http://127.0.0.1:7888", "http://127.0.0.1:7889").unwrap();
        println!("GUARD UPDATE CHECK: {:#?}", guard);
        assert!(!guard.latest_version.is_empty());
        assert!(guard.download_url.ends_with("azureip-guard.exe"));
        assert!(guard.sha256_url.ends_with("SHA256SUMS.txt"));

        let az = check_az_cli_updates(true, "2.94.1", "http://127.0.0.1:7888", "http://127.0.0.1:7889").unwrap();
        println!("AZ CLI UPDATE CHECK: {:#?}", az);
        assert!(!az.latest_version.is_empty());
    }
}
