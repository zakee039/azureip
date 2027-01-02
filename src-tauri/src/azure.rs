use chrono::{Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::config::{
    currency_code_to_symbol, AppConfig, AzureTargetConfig, BillCharges, BillingCycle, BillingSnapshot,
    PublicIpInventory, CREATE_NO_WINDOW,
};

const AZURE_CLI_MSI_URL: &str = "https://aka.ms/installazurecliwindowsx64";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AzureCliInfo {
    pub installed: bool,
    pub az_path: String,
    pub python_exe: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AzureAccountInfo {
    pub logged_in: bool,
    pub user_name: String,
    pub user_type: String,
    pub subscription_id: String,
    pub subscription_name: String,
    pub tenant_id: String,
    pub state: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AzureSubscriptionItem {
    pub id: String,
    pub name: String,
    pub state: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AzureVmItem {
    pub name: String,
    pub resource_group: String,
    pub location: String,
    pub power_state: String,
    pub public_ips: String,
    pub vm_size: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmNetworkInfo {
    pub resource_group: String,
    pub vm_name: String,
    pub power_state: String,
    pub location: String,
    pub nic_name: String,
    pub ip_config_name: String,
    pub pip_name: String,
    pub current_ip: String,
    #[serde(skip)]
    pub pip_resource_guid: String,
    pub sku_name: String,
    pub sku_tier: String,
    pub allocation_method: String,
    pub zones: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanPipItem {
    pub name: String,
    pub resource_group: String,
    pub ip_address: String,
    pub sku: String,
    pub location: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCodeNotice {
    pub url: String,
    pub code: String,
    pub raw_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwapOutcome {
    pub old_ip: String,
    pub new_ip: String,
    pub old_pip_name: String,
    pub new_pip_name: String,
    pub old_pip_deleted: bool,
    pub updated_target: AzureTargetConfig,
    pub message: String,
}

fn find_az_binaries() -> Option<(String, String)> {
    let known_roots = [
        PathBuf::from(r"C:\Program Files\Microsoft SDKs\Azure\CLI2"),
        PathBuf::from(r"C:\Program Files (x86)\Microsoft SDKs\Azure\CLI2"),
    ];
    for root in &known_roots {
        let az_cmd = root.join("wbin").join("az.cmd");
        let py_exe = root.join("python.exe");
        if az_cmd.is_file() {
            let py = if py_exe.is_file() {
                py_exe.to_string_lossy().to_string()
            } else {
                String::new()
            };
            return Some((az_cmd.to_string_lossy().to_string(), py));
        }
    }

    // Fallback: search PATH using where.exe
    let out = Command::new("where.exe")
        .arg("az.cmd")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .or_else(|| {
            Command::new("where.exe")
                .arg("az")
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()
                .filter(|o| o.status.success())
        })?;

    let first = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .to_string();
    let p = PathBuf::from(&first);
    let py = p
        .parent()
        .and_then(|wbin| wbin.parent())
        .map(|root| root.join("python.exe"))
        .filter(|py| py.is_file())
        .map(|py| py.to_string_lossy().to_string())
        .unwrap_or_default();
    Some((first, py))
}

fn build_az_command(az_path: &str, python_exe: &str, args: &[&str], direct_proxy: &str) -> Command {
    let mut cmd = if !python_exe.is_empty() && Path::new(python_exe).is_file() {
        let mut c = Command::new(python_exe);
        c.args(["-IBm", "azure.cli"]).args(args);
        c.env("AZ_INSTALLER", "MSI");
        c
    } else {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", az_path]).args(args);
        c
    };

    cmd.creation_flags(CREATE_NO_WINDOW)
        .env("AZURE_CORE_NO_COLOR", "true")
        .env("AZURE_CORE_COLLECT_TELEMETRY", "false")
        .env("AZURE_CORE_LOGIN_EXPERIENCE_V2", "off")
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1");

    let proxy = direct_proxy.trim();
    if !proxy.is_empty() {
        cmd.env("HTTP_PROXY", proxy)
            .env("HTTPS_PROXY", proxy)
            .env("ALL_PROXY", proxy)
            .env("http_proxy", proxy)
            .env("https_proxy", proxy)
            .env("all_proxy", proxy)
            .env("NO_PROXY", "127.0.0.1,localhost,::1")
            .env("no_proxy", "127.0.0.1,localhost,::1");
    } else {
        cmd.env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .env_remove("ALL_PROXY")
            .env_remove("http_proxy")
            .env_remove("https_proxy")
            .env_remove("all_proxy");
    }
    cmd
}

pub fn run_az(args: &[&str], direct_proxy: &str) -> Result<String, String> {
    let (az_path, python_exe) =
        find_az_binaries().ok_or_else(|| "未检测到 Azure CLI，请先在「Azure CLI」页一键安装".to_string())?;
    let mut cmd = build_az_command(&az_path, &python_exe, args, direct_proxy);
    let output = cmd
        .output()
        .map_err(|e| format!("无法执行 Azure CLI: {}", e))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        Ok(stdout)
    } else {
        let err_line = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty() && !l.trim().starts_with("WARNING:"))
            .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
            .or_else(|| stdout.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("Azure CLI 执行失败");
        Err(err_line.to_string())
    }
}

pub fn detect_azure_cli(direct_proxy: &str) -> AzureCliInfo {
    let Some((az_path, python_exe)) = find_az_binaries() else {
        return AzureCliInfo::default();
    };

    let version = run_az(&["version", "-o", "json"], direct_proxy)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["azure-cli"].as_str().map(str::to_string))
        .unwrap_or_else(|| "已安装".into());

    AzureCliInfo {
        installed: true,
        az_path,
        python_exe,
        version,
    }
}

pub fn install_azure_cli<F>(direct_proxy: &str, mut on_progress: F) -> Result<String, String>
where
    F: FnMut(&str),
{
    on_progress("正在连接微软官方源下载 Azure CLI 64位 MSI...");

    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(600));
    let proxy_str = direct_proxy.trim();
    if !proxy_str.is_empty() {
        let proxy = ureq::Proxy::new(proxy_str).map_err(|e| format!("直连代理格式无效: {}", e))?;
        builder = builder.proxy(proxy);
    }
    let agent = builder.build();

    let resp = agent
        .get(AZURE_CLI_MSI_URL)
        .call()
        .map_err(|e| format!("下载 Azure CLI 安装包失败: {}", e))?;

    let total_bytes: u64 = resp
        .header("Content-Length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let msi_path = std::env::temp_dir().join("azure-cli-latest-x64.msi");
    let mut file = fs::File::create(&msi_path)
        .map_err(|e| format!("无法创建临时安装包文件: {}", e))?;

    let mut reader = resp.into_reader();
    let mut buf = [0u8; 65536];
    let mut downloaded: u64 = 0;
    let mut last_reported_mb: u64 = 0;
    let mut header_sig = [0u8; 4];
    let mut header_filled = 0usize;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("下载流读取失败: {}", e))?;
        if n == 0 {
            break;
        }
        if header_filled < 4 {
            let need = (4 - header_filled).min(n);
            header_sig[header_filled..header_filled + need].copy_from_slice(&buf[..need]);
            header_filled += need;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入安装包失败: {}", e))?;
        downloaded += n as u64;
        let cur_mb = downloaded / (1024 * 1024);
        if cur_mb >= last_reported_mb + 10 {
            last_reported_mb = cur_mb;
            if total_bytes > 0 {
                let total_mb = total_bytes / (1024 * 1024);
                on_progress(&format!("已下载 {} MB / {} MB ...", cur_mb, total_mb));
            } else {
                on_progress(&format!("已下载 {} MB ...", cur_mb));
            }
        }
    }
    drop(file);

    // Verify OLE compound document header for MSI (D0 CF 11 E0)
    if header_filled < 4 || header_sig != [0xD0, 0xCF, 0x11, 0xE0] {
        let _ = fs::remove_file(&msi_path);
        return Err("下载到的文件不是有效的 MSI 安装包，请检查网络或代理设置".into());
    }

    on_progress(&format!(
        "下载完成 ({:.1} MB)，正在调用 msiexec 安装（请在弹出的 UAC 窗口点允许）...",
        downloaded as f64 / (1024.0 * 1024.0)
    ));

    let msi_escaped = msi_path.to_string_lossy().replace('\'', "''");
    let ps = format!(
        "$p = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', '{}', '/qb', '/norestart') -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        msi_escaped
    );

    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("启动 MSI 安装器失败: {}", e))?;

    let _ = fs::remove_file(&msi_path);

    let code = out.status.code().unwrap_or(-1);
    if code == 0 || code == 3010 {
        let info = detect_azure_cli(direct_proxy);
        if info.installed {
            Ok(format!("Azure CLI v{} 安装完成", info.version))
        } else {
            Ok("MSI 安装已完成，请点击刷新检测路径".into())
        }
    } else if code == 1602 {
        Err("已取消安装".into())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("MSI 安装退出码 {} {}", code, err))
    }
}

pub fn get_account(direct_proxy: &str) -> AzureAccountInfo {
    match run_az(&["account", "show", "-o", "json"], direct_proxy) {
        Ok(out) => match serde_json::from_str::<Value>(&out) {
            Ok(v) => AzureAccountInfo {
                logged_in: true,
                user_name: v["user"]["name"].as_str().unwrap_or("").to_string(),
                user_type: v["user"]["type"].as_str().unwrap_or("").to_string(),
                subscription_id: v["id"].as_str().unwrap_or("").to_string(),
                subscription_name: v["name"].as_str().unwrap_or("").to_string(),
                tenant_id: v["tenantId"].as_str().unwrap_or("").to_string(),
                state: v["state"].as_str().unwrap_or("").to_string(),
                error: String::new(),
            },
            Err(e) => AzureAccountInfo {
                logged_in: false,
                error: format!("解析账号 JSON 失败: {}", e),
                ..Default::default()
            },
        },
        Err(e) => AzureAccountInfo {
            logged_in: false,
            error: e,
            ..Default::default()
        },
    }
}

fn is_uuid_str(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Extract the tenant UUID when Azure CLI fails with MFA / interaction required (e.g. AADSTS50076 / AADSTS50079)
/// and asks the user to run `az login --tenant TENANT_ID`.
pub fn extract_mfa_required_tenant(output: &str) -> Option<String> {
    let needs_tenant = output.contains("AADSTS50076")
        || output.contains("AADSTS50079")
        || output.contains("AADSTS53003")
        || output.contains("Status_InteractionRequired")
        || output.contains("az login --tenant")
        || output.contains("Authentication failed against tenant");
    if !needs_tenant {
        return None;
    }

    const ARM_RESOURCE_APP_ID: &str = "797f4846-ba00-4fd7-ba43-dac1f8f63013";

    // Strategy 1: "... against tenant <UUID> ..."
    let lower = output.to_ascii_lowercase();
    if let Some(pos) = lower.find("against tenant ") {
        let rest = &output[pos + "against tenant ".len()..];
        if let Some(tok) = rest.split_whitespace().next() {
            let clean = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            if is_uuid_str(clean) && !clean.eq_ignore_ascii_case(ARM_RESOURCE_APP_ID) {
                return Some(clean.to_string());
            }
        }
    }

    // Strategy 2: Line(s) following `az login --tenant TENANT_ID`
    let mut after_hint = false;
    for line in output.lines() {
        let t = line.trim();
        if t.contains("az login --tenant") {
            after_hint = true;
            continue;
        }
        if after_hint && !t.is_empty() {
            if let Some(tok) = t.split_whitespace().next() {
                let clean = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
                if is_uuid_str(clean) && !clean.eq_ignore_ascii_case(ARM_RESOURCE_APP_ID) {
                    return Some(clean.to_string());
                }
            }
        }
    }

    None
}

fn friendly_login_error(full_output: &str, err_line: &str) -> String {
    if full_output.contains("AADSTS50076")
        || full_output.contains("AADSTS50079")
        || full_output.contains("Status_InteractionRequired")
    {
        if let Some(tid) = extract_mfa_required_tenant(full_output) {
            return format!(
                "该账号租户 ({}) 要求完成 MFA 双重验证（AADSTS50076），已自动记录租户 ID，请重新登录并在浏览器中完成双重验证",
                tid
            );
        }
        return "该账号租户要求完成 MFA 双重验证（AADSTS50076），请在租户 ID 中填入对应租户后重新登录并完成验证".into();
    }
    if err_line.contains("No subscriptions found for") {
        format!(
            "{}（请确认登录了持有有效订阅的 Azure 账号；若订阅在特定目录，请在上方填写租户 ID 或目录域名后再登录）",
            err_line
        )
    } else {
        err_line.to_string()
    }
}

fn run_login_browser_once(
    az_path: &str,
    python_exe: &str,
    direct_proxy: &str,
    tenant: &str,
    active_pid: &Arc<Mutex<Option<u32>>>,
) -> Result<(), (String, String)> {
    let mut owned_args: Vec<String> = vec!["login".into(), "-o".into(), "json".into()];
    if !tenant.trim().is_empty() {
        owned_args.push("--tenant".into());
        owned_args.push(tenant.trim().to_string());
    }
    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();

    let mut cmd = build_az_command(az_path, python_exe, &arg_refs, direct_proxy);
    // Disable Windows WAM broker so az opens the real web browser and lets the user pick any account/tenant.
    cmd.env("AZURE_CORE_ENABLE_BROKER_ON_WINDOWS", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let child = cmd
        .spawn()
        .map_err(|e| (String::new(), format!("无法启动浏览器登录: {}", e)))?;
    if let Ok(mut g) = active_pid.lock() {
        *g = Some(child.id());
    }

    let output = child
        .wait_with_output()
        .map_err(|e| (String::new(), format!("等待浏览器登录失败: {}", e)))?;
    if let Ok(mut g) = active_pid.lock() {
        *g = None;
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let combined = format!("{}\n{}", stderr, stdout);
        let err_line = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty() && !l.trim().starts_with("WARNING:"))
            .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
            .or_else(|| stdout.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("浏览器登录被取消或失败")
            .to_string();
        return Err((combined, err_line));
    }
    Ok(())
}

pub fn login_browser<F>(
    direct_proxy: &str,
    tenant: &str,
    active_pid: &Arc<Mutex<Option<u32>>>,
    mut on_mfa_tenant: F,
) -> Result<AzureAccountInfo, String>
where
    F: FnMut(&str),
{
    let (az_path, python_exe) =
        find_az_binaries().ok_or_else(|| "未检测到 Azure CLI，请先安装".to_string())?;

    if let Err((combined, err_line)) =
        run_login_browser_once(&az_path, &python_exe, direct_proxy, tenant, active_pid)
    {
        if tenant.trim().is_empty() {
            if let Some(mfa_tenant) = extract_mfa_required_tenant(&combined) {
                on_mfa_tenant(&mfa_tenant);
                if let Err((combined2, err_line2)) =
                    run_login_browser_once(&az_path, &python_exe, direct_proxy, &mfa_tenant, active_pid)
                {
                    return Err(friendly_login_error(&combined2, &err_line2));
                }
            } else {
                return Err(friendly_login_error(&combined, &err_line));
            }
        } else {
            return Err(friendly_login_error(&combined, &err_line));
        }
    }

    let acc = get_account(direct_proxy);
    if acc.logged_in {
        Ok(acc)
    } else {
        Err(format!("登录完成但未读取到订阅信息: {}", acc.error))
    }
}

fn run_login_device_code_once<F>(
    az_path: &str,
    python_exe: &str,
    direct_proxy: &str,
    tenant: &str,
    active_pid: &Arc<Mutex<Option<u32>>>,
    on_code: &mut F,
) -> Result<(), (String, String)>
where
    F: FnMut(DeviceCodeNotice),
{
    let mut owned_args: Vec<String> = vec![
        "login".into(),
        "--use-device-code".into(),
        "-o".into(),
        "json".into(),
    ];
    if !tenant.trim().is_empty() {
        owned_args.push("--tenant".into());
        owned_args.push(tenant.trim().to_string());
    }
    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();

    let mut cmd = build_az_command(az_path, python_exe, &arg_refs, direct_proxy);
    cmd.env("AZURE_CORE_ENABLE_BROKER_ON_WINDOWS", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| (String::new(), format!("无法启动设备码登录: {}", e)))?;
    if let Ok(mut g) = active_pid.lock() {
        *g = Some(child.id());
    }

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| (String::new(), "无法读取登录输出".to_string()))?;
    let reader = BufReader::new(stderr);
    let mut err_lines = Vec::new();
    let mut notified = false;

    for line in reader.lines().flatten() {
        let trimmed = line.trim().to_string();
        if !trimmed.is_empty() {
            err_lines.push(trimmed.clone());
        }
        if !notified
            && (trimmed.contains("enter the code ")
                || trimmed.contains("/device")
                || trimmed.contains("devicelogin"))
        {
            let code = extract_device_code(&trimmed);
            if !code.is_empty() {
                let url = extract_device_url(&trimmed);
                notified = true;
                on_code(DeviceCodeNotice {
                    url,
                    code,
                    raw_message: trimmed,
                });
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| (String::new(), format!("等待设备码登录失败: {}", e)))?;
    if let Ok(mut g) = active_pid.lock() {
        *g = None;
    }

    if !status.success() {
        let combined = err_lines.join("\n");
        let msg = err_lines
            .iter()
            .rev()
            .find(|l| {
                !l.starts_with("WARNING:")
                    && !l.contains("To sign in, use a web browser")
            })
            .cloned()
            .unwrap_or_else(|| "设备码登录已取消或超时".into());
        return Err((combined, msg));
    }
    Ok(())
}

pub fn login_device_code<F, M>(
    direct_proxy: &str,
    tenant: &str,
    active_pid: &Arc<Mutex<Option<u32>>>,
    mut on_code: F,
    mut on_mfa_tenant: M,
) -> Result<AzureAccountInfo, String>
where
    F: FnMut(DeviceCodeNotice),
    M: FnMut(&str),
{
    let (az_path, python_exe) =
        find_az_binaries().ok_or_else(|| "未检测到 Azure CLI，请先安装".to_string())?;

    if let Err((combined, msg)) = run_login_device_code_once(
        &az_path,
        &python_exe,
        direct_proxy,
        tenant,
        active_pid,
        &mut on_code,
    ) {
        if tenant.trim().is_empty() {
            if let Some(mfa_tenant) = extract_mfa_required_tenant(&combined) {
                on_mfa_tenant(&mfa_tenant);
                if let Err((combined2, msg2)) = run_login_device_code_once(
                    &az_path,
                    &python_exe,
                    direct_proxy,
                    &mfa_tenant,
                    active_pid,
                    &mut on_code,
                ) {
                    return Err(friendly_login_error(&combined2, &msg2));
                }
            } else {
                return Err(friendly_login_error(&combined, &msg));
            }
        } else {
            return Err(friendly_login_error(&combined, &msg));
        }
    }

    let acc = get_account(direct_proxy);
    if acc.logged_in {
        Ok(acc)
    } else {
        Err("授权完成但无法获取默认订阅".into())
    }
}

pub fn cancel_active_login(active_pid: &Arc<Mutex<Option<u32>>>) -> bool {
    let pid = active_pid.lock().ok().and_then(|mut g| g.take());
    if let Some(id) = pid {
        let _ = Command::new("taskkill.exe")
            .args(["/PID", &id.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        true
    } else {
        false
    }
}

fn extract_device_url(line: &str) -> String {
    for tok in line.split_whitespace() {
        let clean = tok.trim_matches(|c: char| c == '.' || c == ',' || c == ')' || c == '(');
        if clean.starts_with("https://") || clean.starts_with("http://") {
            return clean.to_string();
        }
    }
    "https://login.microsoft.com/device".into()
}

fn extract_device_code(line: &str) -> String {
    if let Some(idx) = line.find("enter the code ") {
        let rest = &line[idx + "enter the code ".len()..];
        let token = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        if !token.is_empty() {
            return token.to_string();
        }
    }
    // Fallback: look for an 8-12 char uppercase alphanumeric token
    for tok in line.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if (8..=12).contains(&clean.len())
            && clean.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && clean.chars().any(|c| c.is_ascii_digit())
            && clean.chars().any(|c| c.is_ascii_uppercase())
        {
            return clean.to_string();
        }
    }
    String::new()
}

pub fn logout(direct_proxy: &str) -> Result<String, String> {
    let _ = run_az(&["logout"], direct_proxy)?;
    Ok("已退出 Azure 登录".into())
}

pub fn list_subscriptions(direct_proxy: &str) -> Result<Vec<AzureSubscriptionItem>, String> {
    let out = run_az(&["account", "list", "-o", "json"], direct_proxy)?;
    let arr: Vec<Value> = serde_json::from_str(&out).map_err(|e| format!("解析订阅列表失败: {}", e))?;
    Ok(arr
        .into_iter()
        .map(|v| AzureSubscriptionItem {
            id: v["id"].as_str().unwrap_or("").to_string(),
            name: v["name"].as_str().unwrap_or("").to_string(),
            state: v["state"].as_str().unwrap_or("").to_string(),
            is_default: v["isDefault"].as_bool().unwrap_or(false),
        })
        .collect())
}

pub fn set_subscription(sub_id: &str, direct_proxy: &str) -> Result<AzureAccountInfo, String> {
    let _ = run_az(&["account", "set", "--subscription", sub_id], direct_proxy)?;
    Ok(get_account(direct_proxy))
}

pub fn list_vms(direct_proxy: &str) -> Result<Vec<AzureVmItem>, String> {
    let out = run_az(&["vm", "list", "-d", "-o", "json"], direct_proxy)?;
    let arr: Vec<Value> = serde_json::from_str(&out).map_err(|e| format!("解析 VM 列表失败: {}", e))?;
    Ok(arr
        .into_iter()
        .map(|v| AzureVmItem {
            name: v["name"].as_str().unwrap_or("").to_string(),
            resource_group: v["resourceGroup"].as_str().unwrap_or("").to_string(),
            location: v["location"].as_str().unwrap_or("").to_string(),
            power_state: v["powerState"].as_str().unwrap_or("").to_string(),
            public_ips: v["publicIps"].as_str().unwrap_or("").to_string(),
            vm_size: v["hardwareProfile"]["vmSize"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        })
        .collect())
}

pub fn inspect_vm_network(
    rg: &str,
    vm_name: &str,
    saved: &AzureTargetConfig,
    direct_proxy: &str,
) -> Result<VmNetworkInfo, String> {
    let vm_out = run_az(&["vm", "show", "-g", rg, "-n", vm_name, "-d", "-o", "json"], direct_proxy)?;
    let vm_val: Value = serde_json::from_str(&vm_out).map_err(|e| format!("解析 VM 详情失败: {}", e))?;

    let power_state = vm_val["powerState"].as_str().unwrap_or("").to_string();
    let vm_location = vm_val["location"].as_str().unwrap_or("").to_string();
    let vm_zones: Vec<String> = vm_val["zones"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|z| z.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let nic_id = vm_val["networkProfile"]["networkInterfaces"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|n| n["primary"].as_bool() == Some(true))
                .or_else(|| arr.first())
        })
        .and_then(|n| n["id"].as_str())
        .ok_or_else(|| "无法读取 VM 网卡 ID".to_string())?;

    let nic_out = run_az(&["network", "nic", "show", "--ids", nic_id, "-o", "json"], direct_proxy)?;
    let nic_val: Value = serde_json::from_str(&nic_out).map_err(|e| format!("解析网卡失败: {}", e))?;

    let nic_name = nic_val["name"].as_str().unwrap_or("").to_string();
    let ip_cfg = nic_val["ipConfigurations"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|c| c["primary"].as_bool() == Some(true))
                .or_else(|| arr.first())
        })
        .ok_or_else(|| "网卡没有 IP 配置".to_string())?;

    let ip_config_name = ip_cfg["name"].as_str().unwrap_or("ipconfig1").to_string();
    let pip_id = ip_cfg["publicIPAddress"]["id"].as_str().unwrap_or("");
    if !pip_id.is_empty() && !saved.subscription_id.is_empty() {
        let scope = format!(
            "/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Network/publicIPAddresses/",
            saved.subscription_id, rg
        );
        if !pip_id.to_ascii_lowercase().starts_with(&scope.to_ascii_lowercase()) {
            return Err("网卡公网 IP 不在已绑定的订阅和资源组内".into());
        }
    }

    let mut pip_name = String::new();
    let mut current_ip = String::new();
    let mut pip_resource_guid = String::new();
    let mut sku_name = if saved.sku_name.is_empty() {
        "Standard".to_string()
    } else {
        saved.sku_name.clone()
    };
    let mut sku_tier = if saved.sku_tier.is_empty() {
        "Regional".to_string()
    } else {
        saved.sku_tier.clone()
    };
    let mut allocation_method = "Static".to_string();
    let mut zones = if !saved.zones.is_empty() {
        saved.zones.clone()
    } else {
        vm_zones
    };
    let mut location = if !vm_location.is_empty() {
        vm_location
    } else {
        saved.location.clone()
    };

    if !pip_id.is_empty() {
        let pip_out = run_az(
            &["network", "public-ip", "show", "--ids", pip_id, "-o", "json"],
            direct_proxy,
        )?;
        let pip_val: Value = serde_json::from_str(&pip_out).map_err(|e| format!("解析公网 IP 失败: {}", e))?;
        pip_name = pip_val["name"].as_str().unwrap_or("").to_string();
        pip_resource_guid = pip_val["resourceGuid"].as_str().unwrap_or_default().into();
        current_ip = pip_val["ipAddress"].as_str().unwrap_or("").to_string();
        if let Some(s) = pip_val["sku"]["name"].as_str() {
            sku_name = s.to_string();
        }
        if let Some(t) = pip_val["sku"]["tier"].as_str() {
            sku_tier = t.to_string();
        }
        if let Some(m) = pip_val["publicIPAllocationMethod"].as_str() {
            allocation_method = m.to_string();
        }
        if let Some(l) = pip_val["location"].as_str() {
            location = l.to_string();
        }
        zones = pip_val["zones"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|z| z.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
    }

    Ok(VmNetworkInfo {
        resource_group: rg.to_string(),
        vm_name: vm_name.to_string(),
        power_state,
        location,
        nic_name,
        ip_config_name,
        pip_name,
        current_ip,
        pip_resource_guid,
        sku_name,
        sku_tier,
        allocation_method,
        zones,
    })
}

pub fn list_orphan_pips(rg: &str, direct_proxy: &str) -> Result<Vec<OrphanPipItem>, String> {
    let args: Vec<&str> = if rg.trim().is_empty() {
        vec!["network", "public-ip", "list", "-o", "json"]
    } else {
        vec!["network", "public-ip", "list", "-g", rg, "-o", "json"]
    };
    let out = run_az(&args, direct_proxy)?;
    let arr: Vec<Value> = serde_json::from_str(&out).map_err(|e| format!("解析公网 IP 列表失败: {}", e))?;
    Ok(arr
        .into_iter()
        .filter(crate::ip_cleanup::unbound)
        .map(|v| OrphanPipItem {
            name: v["name"].as_str().unwrap_or("").to_string(),
            resource_group: v["resourceGroup"].as_str().unwrap_or("").to_string(),
            ip_address: v["ipAddress"].as_str().unwrap_or("未分配").to_string(),
            sku: v["sku"]["name"].as_str().unwrap_or("").to_string(),
            location: v["location"].as_str().unwrap_or("").to_string(),
        })
        .collect())
}

pub fn delete_pip(rg: &str, name: &str, direct_proxy: &str) -> Result<(), String> {
    let _ = run_az(
        &["network", "public-ip", "delete", "-g", rg, "-n", name],
        direct_proxy,
    )?;
    Ok(())
}

fn derive_pip_base_prefix(pip_name: &str, vm_name: &str) -> String {
    let raw = if !pip_name.trim().is_empty() {
        pip_name.trim()
    } else {
        vm_name.trim()
    };
    // Strip previous timestamp suffix like -1229001530 (10 digits) or -20261229001530 (14 digits)
    if let Some((prefix, suffix)) = raw.rsplit_once('-') {
        if (suffix.len() == 10 || suffix.len() == 14) && suffix.chars().all(|c| c.is_ascii_digit()) {
            if !prefix.is_empty() {
                return prefix.to_string();
            }
        }
    }
    if raw.ends_with("-ip") {
        raw.to_string()
    } else {
        format!("{}-ip", raw)
    }
}

fn generate_pip_name(base_prefix: &str) -> String {
    let ts = Local::now().format("%m%d%H%M%S").to_string();
    let max_prefix = 64usize;
    let clean_prefix: String = base_prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .take(max_prefix)
        .collect();
    let prefix = if clean_prefix.is_empty() {
        "azurevm-ip".to_string()
    } else {
        clean_prefix
    };
    format!("{}-{}", prefix.trim_end_matches('-'), ts)
}

fn create_public_ip(
    target: &AzureTargetConfig,
    new_name: &str,
    location: &str,
    sku_name: &str,
    sku_tier: &str,
    zones: &[String],
    direct_proxy: &str,
) -> Result<String, String> {
    let effective_sku = if sku_name.eq_ignore_ascii_case("Basic") {
        // Basic SKU was retired; always create Standard Static for new allocations
        "Standard"
    } else if sku_name.is_empty() {
        "Standard"
    } else {
        sku_name
    };
    let effective_tier = if sku_tier.is_empty() { "Regional" } else { sku_tier };

    let mut owned_args: Vec<String> = vec![
        "network".into(),
        "public-ip".into(),
        "create".into(),
        "-g".into(),
        target.resource_group.clone(),
        "-n".into(),
        new_name.into(),
        "--location".into(),
        location.into(),
        "--sku".into(),
        effective_sku.into(),
        "--tier".into(),
        effective_tier.into(),
        "--allocation-method".into(),
        "Static".into(),
        "--version".into(),
        "IPv4".into(),
        "--tags".into(),
        "managed-by=azureip-guard".into(),
        format!("azureip-guard-vm={}", target.vm_name),
        "--subscription".into(),
        target.subscription_id.clone(),
        "-o".into(),
        "json".into(),
    ];

    if !zones.is_empty() {
        owned_args.push("--zone".into());
        for z in zones {
            if !z.trim().is_empty() {
                owned_args.push(z.trim().to_string());
            }
        }
    }

    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let out = run_az(&arg_refs, direct_proxy)
        .map_err(|e| format!("创建公网 IP {new_name} 失败: {e}"))?;
    let val: Value = serde_json::from_str(&out).map_err(|e| format!("解析新建公网 IP 返回失败: {}", e))?;
    let ip = val["publicIp"]["ipAddress"]
        .as_str()
        .or_else(|| val["ipAddress"].as_str())
        .unwrap_or("")
        .to_string();
    if ip.is_empty() {
        return Err("公网 IP 创建成功但未返回 IPv4 地址".into());
    }
    Ok(ip)
}

/// Swap Azure VM Public IP. Default `delete_first` (student subscription friendly: disassociate -> delete old -> create new -> bind).
pub fn swap_public_ip<F>(
    cfg: &AppConfig,
    check: &mut crate::ip_cleanup::Check,
    force_even_if_stopped: bool,
    mut log_step: F,
) -> Result<SwapOutcome, String>
where
    F: FnMut(&str, &str),
{
    let target = &cfg.azure_target;
    let proxy = cfg.azure_direct_proxy.trim();

    run_az(&["account", "set", "--subscription", target.subscription_id.trim()], proxy)
        .map_err(|e| format!("切换 Azure 订阅失败: {e}"))?;
    let run_scoped = |args: &[&str]| {
        let mut args = args.to_vec();
        args.extend(["--subscription", target.subscription_id.as_str()]);
        run_az(&args, proxy)
    };
    let release = |name: &str| {
        run_scoped(&["network", "public-ip", "delete", "-g", &target.resource_group, "-n", name])
            .map_err(|e| format!("删除公网 IP {name} 失败: {e}"))
    };

    log_step("INFO", &format!("正在检查目标 VM ({}/{}) 网络状态...", target.resource_group, target.vm_name));
    let net = inspect_vm_network(&target.resource_group, &target.vm_name, target, proxy)
        .map_err(|e| format!("检查目标 VM 网络失败: {e}"))?;

    if !force_even_if_stopped
        && !net.power_state.is_empty()
        && !net.power_state.to_ascii_lowercase().contains("running")
    {
        return Err(format!(
            "目标 VM 当前状态为「{}」，并非运行中，已取消换 IP",
            net.power_state
        ));
    }

    check.remember_network(&net)?;
    let old_ip = net.current_ip.clone();
    let old_pip_name = net.pip_name.clone();
    let base_prefix = if !target.pip_prefix.trim().is_empty() {
        target.pip_prefix.trim().to_string()
    } else {
        derive_pip_base_prefix(&old_pip_name, &net.vm_name)
    };

    let mut updated_target = target.clone();
    updated_target.nic_name = net.nic_name.clone();
    updated_target.ip_config_name = net.ip_config_name.clone();
    updated_target.location = net.location.clone();
    updated_target.sku_name = net.sku_name.clone();
    updated_target.sku_tier = net.sku_tier.clone();
    updated_target.zones = net.zones.clone();
    updated_target.pip_prefix = base_prefix.clone();

    let mut new_pip_name;
    let mut new_ip;
    let mut old_pip_deleted = false;

    if cfg.swap_strategy == "create_first" {
        // Create new PIP -> Attach -> Delete old PIP
        new_pip_name = generate_pip_name(&base_prefix);
        log_step("INFO", &format!("先建后删：正在申请新公网 IP ({})...", new_pip_name));
        new_ip = create_public_ip(
            target,
            &new_pip_name,
            &net.location,
            &net.sku_name,
            &net.sku_tier,
            &net.zones,
            proxy,
        )?;
        log_step("INFO", &format!("已申请到新公网 IP: {} ({})，正在绑定至网卡 {}...", new_ip, new_pip_name, net.nic_name));

        run_scoped(&[
            "network",
            "nic",
            "ip-config",
            "update",
            "-g",
            &net.resource_group,
            "--nic-name",
            &net.nic_name,
            "-n",
            &net.ip_config_name,
            "--public-ip-address",
            &new_pip_name,
            "-o",
            "none",
        ])
        .map_err(|e| format!("绑定新公网 IP 失败: {e}"))?;

        if !old_pip_name.is_empty() {
            log_step("INFO", &format!("正在立刻释放并删除旧公网 IP ({} / {})...", old_pip_name, old_ip));
            match release(&old_pip_name) {
                Ok(_) => {
                    old_pip_deleted = true;
                    log_step("INFO", &format!("旧公网 IP ({}) 已彻底删除", old_pip_name));
                }
                Err(e) => {
                    log_step("WARN", &format!("{e}，换 IP 后将复查"));
                }
            }
        } else {
            old_pip_deleted = true;
        }
    } else {
        // Default: delete_first (Student subscription friendly)
        if !old_pip_name.is_empty() {
            log_step(
                "INFO",
                &format!(
                    "先删后建：正在从网卡 {} 解绑旧公网 IP ({} / {})...",
                    net.nic_name, old_pip_name, old_ip
                ),
            );
            run_scoped(&[
                "network",
                "nic",
                "ip-config",
                "update",
                "-g",
                &net.resource_group,
                "--nic-name",
                &net.nic_name,
                "-n",
                &net.ip_config_name,
                "--remove",
                "publicIPAddress",
                "-o",
                "none",
            ])
            .map_err(|e| format!("解绑旧公网 IP 失败: {e}"))?;

            log_step("INFO", &format!("正在立刻删除并释放旧公网 IP ({})...", old_pip_name));
            release(&old_pip_name)?;
            old_pip_deleted = true;
            log_step("INFO", &format!("旧公网 IP ({}) 已释放，等待 3 秒后申请新 IP...", old_pip_name));
            thread::sleep(Duration::from_secs(3));
        } else {
            old_pip_deleted = true;
            log_step("WARN", "检测到网卡当前未绑定公网 IP，直接创建并绑定新 IP...");
        }

        new_pip_name = generate_pip_name(&base_prefix);
        log_step("INFO", &format!("正在创建新公网 IP ({} @ {})...", new_pip_name, net.location));
        new_ip = create_public_ip(
            target,
            &new_pip_name,
            &net.location,
            &net.sku_name,
            &net.sku_tier,
            &net.zones,
            proxy,
        )?;

        // Rare case after delete-first: Azure recycled the exact same IP from the pool
        if cfg.retry_if_same_ip && !old_ip.is_empty() && new_ip == old_ip {
            log_step(
                "WARN",
                &format!("新分配的 IP ({}) 与旧 IP 相同，立刻释放并重试一次...", new_ip),
            );
            if let Err(e) = release(&new_pip_name) {
                log_step("WARN", &format!("{e}，换 IP 后将复查"));
            }
            thread::sleep(Duration::from_secs(5));
            new_pip_name = generate_pip_name(&base_prefix);
            new_ip = create_public_ip(
                target,
                &new_pip_name,
                &net.location,
                &net.sku_name,
                &net.sku_tier,
                &net.zones,
                proxy,
            )?;
        }

        log_step(
            "INFO",
            &format!("新公网 IP 创建成功: {} ({})，正在绑定到网卡 {}...", new_ip, new_pip_name, net.nic_name),
        );
        run_scoped(&[
            "network",
            "nic",
            "ip-config",
            "update",
            "-g",
            &net.resource_group,
            "--nic-name",
            &net.nic_name,
            "-n",
            &net.ip_config_name,
            "--public-ip-address",
            &new_pip_name,
            "-o",
            "none",
        ])
        .map_err(|e| format!("绑定新公网 IP 失败: {e}"))?;
    }

    updated_target.pip_name = new_pip_name.clone();
    updated_target.last_known_ip = new_ip.clone();

    let msg = if old_ip.is_empty() {
        format!("已创建并绑定新 IP: {}", new_ip)
    } else if old_pip_deleted {
        format!("IP 已更换: {} -> {}（旧 IP 已释放）", old_ip, new_ip)
    } else {
        format!("IP 已更换: {} -> {}（旧 IP 待复查）", old_ip, new_ip)
    };

    Ok(SwapOutcome {
        old_ip,
        new_ip,
        old_pip_name,
        new_pip_name,
        old_pip_deleted,
        updated_target,
        message: msg,
    })
}

// ========================== Billing & Traffic Metrics ==========================

fn azure_record_date(value: &Value) -> Option<NaiveDate> {
    match value {
        Value::String(s) if s.len() >= 10 => NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok(),
        Value::String(s) => NaiveDate::parse_from_str(s, "%Y%m%d").ok(),
        Value::Number(n) => NaiveDate::parse_from_str(&n.to_string(), "%Y%m%d").ok(),
        _ => None,
    }
}

/// Keep partial UTC-day measurements out of all daily averages.
#[derive(Default, Debug, PartialEq)]
struct DailyTotals {
    before_today: Option<f64>,
    today: Option<f64>,
    through: Option<NaiveDate>,
}

impl DailyTotals {
    fn record(&mut self, cycle: BillingCycle, date: NaiveDate, value: f64) {
        if date == cycle.today {
            *self.today.get_or_insert(0.0) += value;
        } else if cycle.includes(date) {
            *self.before_today.get_or_insert(0.0) += value;
            self.through = self.through.max(Some(date));
        }
    }

    fn total(&self) -> Option<f64> {
        match (self.before_today, self.today) {
            (Some(prior), Some(current)) => Some(prior + current),
            (prior, current) => prior.or(current),
        }
    }
}

fn outbound_gb(val: &Value, cycle: BillingCycle) -> Option<DailyTotals> {
    let mut totals = DailyTotals::default();
    for item in val["value"].as_array()? {
        for series in item["timeseries"].as_array()? {
            for point in series["data"].as_array()? {
                let Some(bytes) = point["total"].as_f64() else {
                    continue;
                };
                let date = azure_record_date(&point["timeStamp"])
                    .or_else(|| azure_record_date(&point["timestamp"]))?;
                totals.record(cycle, date, bytes / 1_073_741_824.0);
            }
        }
    }
    totals.total().map(|_| totals)
}

fn fetch_vm_outbound_gb(
    sub_id: &str,
    rg: &str,
    vm_name: &str,
    cycle: BillingCycle,
    end_iso: &str,
    direct_proxy: &str,
) -> Result<DailyTotals, String> {
    let resource_id = format!(
        "/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Compute/virtualMachines/{}",
        sub_id, rg, vm_name
    );
    let start_iso = format!("{}T00:00:00Z", cycle.start);

    for metric in ["Network Out Total", "Network Out"] {
        let out = run_az(
            &[
                "monitor",
                "metrics",
                "list",
                "--resource",
                &resource_id,
                "--metric",
                metric,
                "--start-time",
                &start_iso,
                "--end-time",
                end_iso,
                "--interval",
                "P1D",
                "--aggregation",
                "Total",
                "-o",
                "json",
            ],
            direct_proxy,
        );
        if let Ok(json_str) = out {
            if let Ok(val) = serde_json::from_str::<Value>(&json_str) {
                if let Some(result) = outbound_gb(&val, cycle) {
                    return Ok(result);
                }
            }
        }
    }
    Err("未读取到 VM 出站流量指标".into())
}

fn standard_internet_egress(meter: &str) -> bool {
    let name = meter.to_ascii_lowercase();
    name.contains("data transfer out")
        && !name.contains("intra")
        && !name.contains("intercontinental")
        && !name.contains("inter-")
        && !name.contains("inter ")
}

fn static_public_ipv4(meter: &str) -> bool {
    let name = meter.to_ascii_lowercase();
    name.contains("public ip") && name.contains("static") && !name.contains("ipv6")
}

impl BillCharges {
    fn add_meter(&mut self, category: &str, meter: &str, charge: f64) {
        if static_public_ipv4(meter) {
            self.public_ip += charge;
        } else if category.eq_ignore_ascii_case("Bandwidth") {
            self.bandwidth += charge;
            if standard_internet_egress(meter) {
                self.standard_egress += charge;
            }
        } else {
            self.other += charge;
        }
    }
}

#[derive(Default)]
struct MeteredBill {
    totals: DailyTotals,
    currency: String,
    charges: BillCharges,
    completed: BillCharges,
}

impl MeteredBill {
    fn record(
        &mut self,
        cycle: BillingCycle,
        date: NaiveDate,
        charge: f64,
        currency: &str,
        category: &str,
        meter: &str,
    ) -> Result<(), String> {
        if self.currency.is_empty() {
            self.currency = currency.into();
        } else if !currency.is_empty() && !self.currency.eq_ignore_ascii_case(currency) {
            return Err("账单包含不同币种".into());
        }
        self.totals.record(cycle, date, charge);
        self.charges.add_meter(category, meter, charge);
        if cycle.includes(date) {
            self.completed.add_meter(category, meter, charge);
        }
        Ok(())
    }
}

fn fetch_month_cost_via_cost_mgmt(
    sub_id: &str,
    cycle: BillingCycle,
    direct_proxy: &str,
) -> Result<MeteredBill, String> {
    let url = format!(
        "https://management.azure.com/subscriptions/{}/providers/Microsoft.CostManagement/query?api-version=2023-11-01",
        sub_id
    );
    let body = serde_json::json!({
        "type": "ActualCost",
        "timeframe": "Custom",
        "timePeriod": {
            "from": format!("{}T00:00:00Z", cycle.start),
            "to": format!("{}T23:59:59Z", cycle.today)
        },
        "dataset": {
            "granularity": "Daily",
            "grouping": [
                { "type": "Dimension", "name": "MeterCategory" },
                { "type": "Dimension", "name": "Meter" }
            ],
            "aggregation": {
                "totalCost": { "name": "Cost", "function": "Sum" }
            }
        }
    })
    .to_string();

    let tmp_body = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    fs::write(tmp_body.path(), &body).map_err(|e| format!("写入查询临时文件失败: {}", e))?;
    let body_arg = format!("@{}", tmp_body.path().to_string_lossy());
    let res = run_az(
        &[
            "rest",
            "--method",
            "post",
            "--url",
            &url,
            "--headers",
            "Content-Type=application/json",
            "--body",
            &body_arg,
            "-o",
            "json",
        ],
        direct_proxy,
    );
    drop(tmp_body);

    let out = res?;
    let val: Value = serde_json::from_str(&out).map_err(|e| format!("解析 CostManagement 返回失败: {}", e))?;

    parse_daily_cost(&val, cycle)
}

fn parse_daily_cost(val: &Value, cycle: BillingCycle) -> Result<MeteredBill, String> {
    if val["properties"]["nextLink"].as_str().is_some_and(|url| !url.is_empty()) {
        return Err("每日费用数据不完整".into());
    }
    let cols = val["properties"]["columns"].as_array().ok_or("费用响应缺少列")?;
    let rows = val["properties"]["rows"].as_array().ok_or("费用响应缺少明细")?;
    let index = |field: &str| {
        cols.iter().position(|col| col["name"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(field)))
    };
    let cost_idx = index("Cost").or_else(|| index("PreTaxCost")).ok_or("缺少费用列")?;
    let date_idx = index("UsageDate").ok_or("缺少费用日期")?;
    let currency_idx = index("Currency");
    let category_idx = index("MeterCategory").ok_or("缺少计量类别")?;
    let meter_idx = index("Meter").or_else(|| index("MeterName")).ok_or("缺少计量表名称")?;
    let mut bill = MeteredBill::default();
    for row in rows {
        let date = azure_record_date(&row[date_idx]).ok_or("费用日期无效")?;
        if date < cycle.start || date > cycle.today {
            continue;
        }
        let amount = row[cost_idx].as_f64().ok_or("费用无效")?;
        let currency = currency_idx.and_then(|idx| row[idx].as_str()).unwrap_or("");
        let category = row[category_idx].as_str().unwrap_or("");
        let meter = row[meter_idx].as_str().unwrap_or("");
        bill.record(cycle, date, amount, currency, category, meter)?;
    }
    bill.totals.total().ok_or("暂无账单记录")?;
    Ok(bill)
}

struct UsageDetailsInsights {
    bill: MeteredBill,
    detected_free_gb: Option<f64>,
    egress_unit_price_billing: Option<f64>,
    egress_unit_price_usd: Option<f64>,
    ip_hourly_rate: Option<f64>,
}

fn snap_free_gb(v: f64) -> f64 {
    if (v - v.round()).abs() <= 0.15 {
        v.round()
    } else {
        (v * 10.0).round() / 10.0
    }
}

fn parse_usage_details_insights(val: &Value, cycle: BillingCycle, base_free_gb: f64) -> Result<UsageDetailsInsights, String> {
    let items = val["value"]
        .as_array()
        .ok_or_else(|| "usageDetails 无数据".to_string())?;

    let mut bill = MeteredBill::default();
    let mut extra_free_gb = 0.0f64;
    let mut std_free_gb = 0.0f64;
    let mut paid_egress_gb = 0.0f64;
    let mut paid_egress_cost_billing = 0.0f64;
    let mut paid_egress_usd_weighted = 0.0f64;
    let mut ip_hours = 0.0;
    let mut ip_cost = 0.0;

    for item in items {
        let p = &item["properties"];
        let date = azure_record_date(&p["date"])
            .or_else(|| azure_record_date(&p["usageStart"]))
            .ok_or("用量明细缺少有效日期")?;
        if date < cycle.start || date > cycle.today {
            continue;
        }
        let c = p["costInBillingCurrency"]
            .as_f64()
            .or_else(|| p["cost"].as_f64())
            .or_else(|| p["pretaxCost"].as_f64())
            .ok_or("用量明细缺少费用")?;
        let qty = p["quantity"].as_f64().unwrap_or(0.0);
        let unit_price = p["unitPrice"]
            .as_f64()
            .or_else(|| p["effectivePrice"].as_f64())
            .unwrap_or(0.0);
        let cat = p["meterCategory"]
            .as_str()
            .or_else(|| p["meterDetails"]["meterCategory"].as_str())
            .unwrap_or("");
        let name = p["meterName"]
            .as_str()
            .or_else(|| p["meterDetails"]["meterName"].as_str())
            .unwrap_or("");
        let currency = p["billingCurrencyCode"].as_str().or_else(|| p["currency"].as_str()).unwrap_or("");
        bill.record(cycle, date, c, currency, cat, name)?;

        // Partial charges count toward spend, never toward the unit price.
        if date == cycle.today {
            continue;
        }
        if cat.eq_ignore_ascii_case("Bandwidth") {
            if standard_internet_egress(name) && qty > 0.0 {
                if unit_price <= 0.0 && c <= 0.0001 {
                    if name.to_ascii_lowercase().contains("free") {
                        extra_free_gb += qty;
                    } else {
                        std_free_gb += qty;
                    }
                } else if unit_price > 0.0 {
                    paid_egress_gb += qty;
                    paid_egress_cost_billing += c;
                    paid_egress_usd_weighted += unit_price * qty;
                }
            }
        } else if static_public_ipv4(name) && c > 0.0 && qty > 0.0 {
            let unit = p["unitOfMeasure"].as_str().unwrap_or("").to_ascii_lowercase();
            if unit.is_empty() || unit.contains("hour") {
                ip_hours += qty;
                ip_cost += c;
            }
        }
    }

    let base_free = if base_free_gb > 0.0 { base_free_gb } else { 100.0 };
    let detected_free_gb = if paid_egress_gb > 0.0 && (extra_free_gb + std_free_gb) >= 1.0 {
        Some(snap_free_gb(extra_free_gb + std_free_gb))
    } else if extra_free_gb >= 1.0 && std_free_gb > 0.0 {
        // Extra "- Free" bucket (e.g. 15G) already finished and spilled into the main $0 tier (100G)
        Some(snap_free_gb(extra_free_gb + std_free_gb.max(base_free)))
    } else if std_free_gb > base_free + 0.5 {
        Some(snap_free_gb(extra_free_gb + std_free_gb))
    } else {
        None
    };

    let (egress_unit_price_billing, egress_unit_price_usd) =
        if paid_egress_gb > 0.0 && paid_egress_cost_billing > 0.0 {
            (
                Some((paid_egress_cost_billing / paid_egress_gb * 10000.0).round() / 10000.0),
                Some((paid_egress_usd_weighted / paid_egress_gb * 10000.0).round() / 10000.0),
            )
        } else {
            (None, None)
        };

    bill.totals.total().ok_or("暂无账单记录")?;
    Ok(UsageDetailsInsights {
        bill,
        ip_hourly_rate: (ip_hours > 0.0).then(|| ip_cost / ip_hours),
        detected_free_gb,
        egress_unit_price_billing,
        egress_unit_price_usd,
    })
}

/// Query Consumption usageDetails for current cycle and extract total cost + real meter pricing insights.
fn fetch_usage_details_insights(
    sub_id: &str,
    cycle: BillingCycle,
    base_free_gb: f64,
    direct_proxy: &str,
) -> Result<UsageDetailsInsights, String> {
    let url = format!(
        "https://management.azure.com/subscriptions/{}/providers/Microsoft.Consumption/usageDetails?api-version=2021-10-01&$filter=properties/usageStart%20ge%20'{}'",
        sub_id, cycle.start
    );
    let out = run_az(&["rest", "--method", "get", "--url", &url, "-o", "json"], direct_proxy)?;
    let val: Value = serde_json::from_str(&out).map_err(|e| format!("解析 usageDetails 失败: {}", e))?;
    if val["nextLink"].as_str().is_some_and(|link| !link.is_empty()) {
        return Err("用量明细分页，改用按日费用".into());
    }
    parse_usage_details_insights(&val, cycle, base_free_gb)
}

fn parse_billing_scope_from_id(id: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = id.split('/').collect();
    let mut ba = String::new();
    let mut bp = String::new();
    for w in parts.windows(2) {
        if w[0].eq_ignore_ascii_case("billingAccounts") {
            ba = w[1].to_string();
        } else if w[0].eq_ignore_ascii_case("billingProfiles") {
            bp = w[1].to_string();
        }
    }
    if !ba.is_empty() && !bp.is_empty() {
        Some((ba, bp))
    } else {
        None
    }
}

struct CreditProbeOutcome {
    balance_value: Option<f64>,
    balance_currency: String,
    exchange_rate: f64, // USD -> billingCurrency official exchange rate
    expiry_date: Option<String>,
}

/// Probe Azure MCA Credit BalanceSummary, Lots, and Education Grants for native remaining balance,
/// Microsoft's official FX rate, and expiration date. Never returns `offerCap` as remaining balance.
fn probe_student_balance_and_expiry(direct_proxy: &str) -> CreditProbeOutcome {
    let mut scopes: Vec<(String, String)> = Vec::new();
    let mut expiry: Option<String> = None;

    // 1. Check Microsoft.Education/grants for expirationDate + exact billingAccount/billingProfile IDs
    let edu_url = "https://management.azure.com/providers/Microsoft.Education/grants?includeAllocatedBudget=true&api-version=2021-12-01-preview";
    if let Ok(out) = run_az(&["rest", "--method", "get", "--url", edu_url, "-o", "json"], direct_proxy) {
        if let Ok(val) = serde_json::from_str::<Value>(&out) {
            if let Some(arr) = val["value"].as_array() {
                for item in arr {
                    if expiry.is_none() {
                        expiry = item["properties"]["expirationDate"]
                            .as_str()
                            .map(|s| s.chars().take(10).collect::<String>());
                    }
                    if let Some(id) = item["id"].as_str() {
                        if let Some(scope) = parse_billing_scope_from_id(id) {
                            if !scopes.contains(&scope) {
                                scopes.push(scope);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Fallback scope discovery via Microsoft.Billing/billingAccounts -> billingProfiles
    if scopes.is_empty() {
        let ba_url = "https://management.azure.com/providers/Microsoft.Billing/billingAccounts?api-version=2024-04-01";
        if let Ok(out) = run_az(&["rest", "--method", "get", "--url", ba_url, "-o", "json"], direct_proxy) {
            if let Ok(val) = serde_json::from_str::<Value>(&out) {
                if let Some(accounts) = val["value"].as_array() {
                    for acc in accounts {
                        let ba_name = acc["name"].as_str().unwrap_or("");
                        if ba_name.is_empty() {
                            continue;
                        }
                        let bp_url = format!(
                            "https://management.azure.com/providers/Microsoft.Billing/billingAccounts/{}/billingProfiles?api-version=2024-04-01",
                            ba_name
                        );
                        if let Ok(bp_out) = run_az(&["rest", "--method", "get", "--url", &bp_url, "-o", "json"], direct_proxy) {
                            if let Ok(bp_val) = serde_json::from_str::<Value>(&bp_out) {
                                if let Some(profiles) = bp_val["value"].as_array() {
                                    for prof in profiles {
                                        let bp_name = prof["name"].as_str().unwrap_or("");
                                        if !bp_name.is_empty() {
                                            let pair = (ba_name.to_string(), bp_name.to_string());
                                            if !scopes.contains(&pair) {
                                                scopes.push(pair);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Query native remaining balance & official FX rate from Microsoft.Consumption/credits/balanceSummary
    let mut balance_value: Option<f64> = None;
    let mut balance_currency = String::new();
    let mut exchange_rate = 0.0f64;

    for (ba_name, bp_name) in &scopes {
        let bal_url = format!(
            "https://management.azure.com/providers/Microsoft.Billing/billingAccounts/{}/billingProfiles/{}/providers/Microsoft.Consumption/credits/balanceSummary?api-version=2024-08-01",
            ba_name, bp_name
        );
        if let Ok(bout) = run_az(&["rest", "--method", "get", "--url", &bal_url, "-o", "json"], direct_proxy) {
            if let Ok(bv) = serde_json::from_str::<Value>(&bout) {
                let bs = &bv["properties"]["balanceSummary"];
                // Use native billingCurrency value directly when returned by Azure (e.g. CNY / EUR / USD)
                let est_billing = &bs["estimatedBalanceInBillingCurrency"];
                if let Some(val) = est_billing["value"].as_f64() {
                    balance_value = Some(val);
                    balance_currency = est_billing["currency"]
                        .as_str()
                        .or_else(|| bv["properties"]["billingCurrency"].as_str())
                        .unwrap_or("USD")
                        .to_string();
                    exchange_rate = est_billing["exchangeRate"].as_f64().unwrap_or(1.0);
                } else if let Some(est) = bs["estimatedBalance"]["value"].as_f64() {
                    balance_value = Some(est);
                    balance_currency = bs["estimatedBalance"]["currency"]
                        .as_str()
                        .unwrap_or("USD")
                        .to_string();
                    exchange_rate = 1.0;
                } else if let Some(cur_bal) = bs["currentBalance"]["value"].as_f64() {
                    balance_value = Some(cur_bal);
                    balance_currency = bs["currentBalance"]["currency"]
                        .as_str()
                        .unwrap_or("USD")
                        .to_string();
                    exchange_rate = 1.0;
                }
                if balance_value.is_some() {
                    break;
                }
            }
        }
    }

    // 4. If expirationDate is still missing, query Microsoft.Consumption/lots
    if expiry.is_none() {
        for (ba_name, bp_name) in &scopes {
            let lots_url = format!(
                "https://management.azure.com/providers/Microsoft.Billing/billingAccounts/{}/billingProfiles/{}/providers/Microsoft.Consumption/lots?api-version=2024-08-01",
                ba_name, bp_name
            );
            if let Ok(lout) = run_az(&["rest", "--method", "get", "--url", &lots_url, "-o", "json"], direct_proxy) {
                if let Ok(lv) = serde_json::from_str::<Value>(&lout) {
                    if let Some(arr) = lv["value"].as_array() {
                        if let Some(first) = arr.first() {
                            expiry = first["properties"]["expirationDate"]
                                .as_str()
                                .map(|s| s.chars().take(10).collect::<String>());
                            if expiry.is_some() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    CreditProbeOutcome {
        balance_value,
        balance_currency,
        exchange_rate,
        expiry_date: expiry,
    }
}

fn public_ip_inventory(items: &[Value]) -> PublicIpInventory {
    let mut counts = PublicIpInventory { allocated: 0, unbound: 0 };
    for ip in items {
        let version = ip.get("publicIPAddressVersion").unwrap_or(&ip["publicIpAddressVersion"]);
        let allocation = ip.get("publicIPAllocationMethod").unwrap_or(&ip["publicIpAllocationMethod"]);
        if version != "IPv4" || allocation != "Static"
            || ip["ipAddress"].as_str().is_none_or(str::is_empty)
            || ip["publicIpPrefix"].is_object() || ip["publicIPPrefix"].is_object()
        {
            continue;
        }
        counts.allocated += 1;
        if crate::ip_cleanup::unbound(ip) {
            counts.unbound += 1;
        }
    }
    counts
}

pub fn fetch_public_ip_inventory(sub_id: &str, proxy: &str) -> Option<PublicIpInventory> {
    let out = run_az(&["network", "public-ip", "list", "--subscription", sub_id, "-o", "json"], proxy).ok()?;
    let ips: Vec<Value> = serde_json::from_str(&out).ok()?;
    Some(public_ip_inventory(&ips))
}

fn project_ip_charges(
    cycle: BillingCycle,
    prior: f64,
    through: Option<NaiveDate>,
    hourly: f64,
    active: u32,
) -> f64 {
    // Charges already incurred during IP rotations stay on the bill.
    let covered = cycle.covered_days(through);
    let remaining_hours = f64::from(cycle.days - covered) * 24.0;
    let forecast = prior + remaining_hours * hourly * f64::from(active);
    (forecast * 100.0).round() / 100.0
}

/// Reprice only the remaining IP hours. Keep the posted invoice intact.
pub fn update_ip_forecast(snap: &mut BillingSnapshot, ips: PublicIpInventory, cycle: BillingCycle) {
    snap.public_ips = Some(ips);
    if let Some(rate) = snap.ip_hourly_rate {
        let prior = snap.charges_before_today.map_or(0.0, |charges| charges.public_ip);
        snap.fixed_cost = project_ip_charges(cycle, prior, snap.cost_through, rate, ips.allocated);
        snap.fixed_cost_source = "azure_api".into();
    }
}

pub fn fetch_billing_and_traffic(
    cfg: &AppConfig,
    logged_in: bool,
    sub_id_fallback: &str,
    prev: Option<&BillingSnapshot>,
) -> BillingSnapshot {
    let bcfg = &cfg.billing;
    let now = Utc::now();
    let cycle = BillingCycle::new(now.date_naive(), bcfg.traffic_billing_day);
    let official_usd_per_gb = crate::config::official_egress_usd_per_gb(&cfg.azure_target.location);

    let mut snap = BillingSnapshot {
        subscription_id: String::new(),
        traffic_used_gb: None,
        traffic_free_gb: if bcfg.free_traffic_gb > 0.0 {
            bcfg.free_traffic_gb
        } else {
            100.0
        },
        traffic_free_source: "config".into(),
        traffic_source: "none".into(),
        month_cost: None,
        cost_before_today: None,
        charges: None,
        charges_before_today: None,
        public_ips: None,
        ip_hourly_rate: None,
        cost_today: None,
        traffic_before_today_gb: None,
        traffic_today_gb: None,
        fixed_cost: bcfg.fixed_monthly_cost_usd.max(0.0),
        fixed_cost_source: "usd".into(),
        cost_source: "none".into(),
        egress_unit_price: official_usd_per_gb,
        egress_unit_price_usd: official_usd_per_gb,
        egress_price_source: "official_rate".into(),
        balance: bcfg.manual_balance,
        balance_source: if bcfg.manual_balance.is_some() {
            "calibrated".into()
        } else {
            "none".into()
        },
        expiry_date: bcfg.expiry_date.trim().to_string(),
        expiry_source: if bcfg.expiry_date.trim().is_empty() {
            "none".into()
        } else {
            "config".into()
        },
        currency_symbol: "$".into(),
        raw_currency: "USD".into(),
        exchange_rate: 1.0,
        updated_at: Local::now().format("%H:%M:%S").to_string(),
        updated_epoch: now.timestamp(),
        status_note: String::new(),
        cycle_start: Some(cycle.start),
        cycle_days: cycle.days,
        cost_through: None,
        traffic_through: None,
        cycle_elapsed_days: 0,
        traffic_elapsed_days: 0,
        remaining_days: None,
        projected_month_traffic_gb: None,
        budget_monthly_traffic_gb: None,
        projected_month_cost: None,
        cost_projection_mode: "none".into(),
        dynamic_monthly_budget: None,
        estimated_runway_days: None,
        estimated_exhaust_date: String::new(),
        cost_level: "none".into(),
        cost_overspeed: false,
    };

    if !logged_in {
        snap.status_note = "Azure 未授权，仅显示本地配置值".into();
        crate::config::recompute_billing_pace_at(&mut snap, bcfg, cycle.today);
        return snap;
    }

    let sub_id = if !cfg.azure_target.subscription_id.trim().is_empty() {
        cfg.azure_target.subscription_id.trim()
    } else {
        sub_id_fallback.trim()
    };
    if sub_id.is_empty() {
        snap.status_note = "缺少订阅 ID".into();
        crate::config::recompute_billing_pace_at(&mut snap, bcfg, cycle.today);
        return snap;
    }
    snap.subscription_id = sub_id.to_string();
    let same_sub_prev = prev.filter(|p| !p.subscription_id.is_empty() && p.subscription_id == sub_id);

    let proxy = cfg.azure_direct_proxy.trim();
    let mut notes: Vec<String> = Vec::new();

    // Keep the live total and its completed-day baseline in the same refresh.
    if cfg.azure_target.is_configured() {
        match fetch_vm_outbound_gb(
            sub_id,
            &cfg.azure_target.resource_group,
            &cfg.azure_target.vm_name,
            cycle,
            &now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            proxy,
        ) {
            Ok(traffic) => {
                snap.traffic_through = traffic.through;
                snap.traffic_before_today_gb = traffic.before_today;
                snap.traffic_today_gb = traffic.today;
                snap.traffic_used_gb = traffic.total();
                snap.traffic_source = "monitor".into();
            }
            Err(e) => notes.push(format!("流量: {}", e)),
        }
    } else {
        notes.push("未绑定 VM（无法拉取流量）".into());
    }

    // 2. Balance, Official FX Rate & Expiry
    let credit = probe_student_balance_and_expiry(proxy);
    if let Some(bal_val) = credit.balance_value {
        snap.balance = Some((bal_val * 100.0).round() / 100.0);
        snap.balance_source = "azure_api".into();
        if !credit.balance_currency.is_empty() {
            snap.raw_currency = credit.balance_currency.clone();
            snap.currency_symbol = currency_code_to_symbol(&snap.raw_currency);
        }
        if credit.exchange_rate > 0.0 {
            snap.exchange_rate = credit.exchange_rate;
        }
    } else if bcfg.manual_balance.is_none() {
        notes.push("余额 API 未返回，可在下方手动校准".into());
    }

    if let Some(exp) = credit.expiry_date {
        if !exp.is_empty() {
            snap.expiry_date = exp;
            snap.expiry_source = "azure_api".into();
        }
    }

    // Daily Cost Management rows can arrive before the corresponding usage details.
    let usage = fetch_usage_details_insights(sub_id, cycle, bcfg.free_traffic_gb, proxy).ok();
    let daily = fetch_month_cost_via_cost_mgmt(sub_id, cycle, proxy);
    if let Some(ins) = &usage {
        if let Some(free_gb) = ins.detected_free_gb {
            snap.traffic_free_gb = free_gb;
            snap.traffic_free_source = "azure_api".into();
        }
        if let Some(rate_billing) = ins.egress_unit_price_billing {
            snap.egress_unit_price = rate_billing;
            snap.egress_price_source = "azure_api".into();
        }
        if let Some(rate_usd) = ins.egress_unit_price_usd {
            snap.egress_unit_price_usd = rate_usd;
        }
    }

    let bill = match &daily {
        Ok(bill) => Some((bill, "cost_api")),
        Err(_) => usage.as_ref().map(|ins| (&ins.bill, "usage_api")),
    };
    if let Some((bill, source)) = bill {
        let MeteredBill { totals: costs, currency, charges, completed } = bill;
        snap.charges = Some(*charges);
        snap.charges_before_today = costs.before_today.map(|_| *completed);
        if !currency.is_empty() {
            snap.raw_currency.clone_from(currency);
            snap.currency_symbol = currency_code_to_symbol(&snap.raw_currency);
        }
        snap.cost_through = costs.through;
        snap.cost_before_today = costs.before_today;
        snap.cost_today = costs.today;
        snap.month_cost = costs.total();
        snap.cost_source = source.into();
    } else {
        notes.push("Azure 暂无可用账单".into());
    }

    // Carry forward previously detected azure_api parameters within the same subscription (e.g. start of new month)
    if snap.traffic_free_source != "azure_api" {
        if let Some(p) = same_sub_prev {
            if p.traffic_free_source == "azure_api" && p.traffic_free_gb > 0.0 {
                snap.traffic_free_gb = p.traffic_free_gb;
                snap.traffic_free_source = "azure_api".into();
            }
        }
    }

    // 4. Resolve effective FX rate, real vs official egress unit price, and real vs official fixed monthly cost
    let effective_fx = if snap.raw_currency.eq_ignore_ascii_case("USD") {
        1.0
    } else if snap.exchange_rate > 0.0 && snap.exchange_rate != 1.0 {
        snap.exchange_rate
    } else if snap.raw_currency.eq_ignore_ascii_case("CNY") {
        7.0
    } else {
        1.0
    };
    snap.exchange_rate = effective_fx;

    if snap.egress_price_source != "azure_api" {
        if let Some(p) = same_sub_prev.filter(|p| {
            p.egress_price_source == "azure_api"
                && p.egress_unit_price > 0.0
                && p.raw_currency.eq_ignore_ascii_case(&snap.raw_currency)
        }) {
            snap.egress_unit_price = p.egress_unit_price;
            snap.egress_unit_price_usd = p.egress_unit_price_usd;
            snap.egress_price_source = "azure_api".into();
        } else {
            snap.egress_unit_price_usd = official_usd_per_gb;
            snap.egress_unit_price = (official_usd_per_gb * effective_fx * 10000.0).round() / 10000.0;
            snap.egress_price_source = "official_rate".into();
        }
    }

    // Keep the measured unit price across cycle boundaries, never the previous
    // month's total. A new allocation count can change the forecast immediately.
    let previous = same_sub_prev.filter(|p| p.raw_currency.eq_ignore_ascii_case(&snap.raw_currency));
    snap.ip_hourly_rate = usage.as_ref()
        .filter(|ins| ins.bill.currency.eq_ignore_ascii_case(&snap.raw_currency))
        .and_then(|ins| ins.ip_hourly_rate)
        .or_else(|| previous.and_then(|p| p.ip_hourly_rate));
    snap.public_ips = fetch_public_ip_inventory(sub_id, proxy);
    let prior_ip = snap.charges_before_today.map_or(0.0, |charges| charges.public_ip);
    if let Some(ips) = snap.public_ips.filter(|_| snap.ip_hourly_rate.is_some()) {
        update_ip_forecast(&mut snap, ips, cycle);
    } else if let Some(p) = previous.filter(|p| {
        p.fixed_cost_source == "azure_api" && p.ip_hourly_rate.is_some()
            && p.cycle_start == Some(cycle.start) && snap.public_ips.is_none()
    }) {
        snap.fixed_cost = p.fixed_cost;
        snap.fixed_cost_source = "azure_api".into();
    } else {
        let fallback = bcfg.fixed_monthly_cost_usd.max(0.0) * effective_fx;
        snap.fixed_cost = (fallback.max(prior_ip) * 100.0).round() / 100.0;
        snap.fixed_cost_source = if snap.raw_currency.eq_ignore_ascii_case("USD") {
            "usd".into()
        } else {
            "fx_converted".into()
        };
    }

    snap.status_note = if notes.is_empty() {
        format!("已同步 ({})", snap.updated_at)
    } else {
        notes.join("；")
    };
    crate::config::recompute_billing_pace_at(&mut snap, bcfg, cycle.today);
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    fn december_cycle() -> BillingCycle {
        BillingCycle::new(NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(), 1)
    }

    #[test]
    fn idle_ip_cleanup_recalculates_only_future_hours_and_preserves_posted_charges() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let cycle = BillingCycle::new(today, 1);
        let mut bill = BillingSnapshot {
            cycle_start: Some(cycle.start),
            cost_through: today.pred_opt(),
            charges_before_today: Some(BillCharges { public_ip: 1.63, ..Default::default() }),
            month_cost: Some(1.76),
            cost_before_today: Some(1.63),
            cost_today: Some(0.13),
            ip_hourly_rate: Some(0.03336),
            ..Default::default()
        };
        let cfg = crate::config::BillingConfig::default();
        for (allocated, unbound, expected) in [(2, 1, 49.67), (1, 0, 25.65)] {
            update_ip_forecast(&mut bill, PublicIpInventory { allocated, unbound }, cycle);
            crate::config::recompute_billing_pace_at(&mut bill, &cfg, today);
            assert_eq!(bill.public_ips.unwrap().unbound, unbound);
            assert_eq!(bill.month_cost, Some(1.76));
            assert_eq!(bill.fixed_cost, expected);
        }
    }

    #[test]
    fn costs_reconcile_by_meter_without_multiplying_ip_rotations() {
        let cycle = BillingCycle::new(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(), 1);
        let cost = serde_json::json!({"properties":{
            "columns":[{"name":"Cost"},{"name":"UsageDate"},{"name":"MeterCategory"},{"name":"Meter"},{"name":"Currency"}],
            "rows":[
                [1.62755979,20270101,"Virtual Network","Standard IPv4 Static Public IP","CNY"],
                [0.00035646,20270101,"Bandwidth","Intra Continent Data Transfer Out","CNY"],
                [0.0,20270101,"Bandwidth","Standard Data Transfer Out - Free","CNY"],
                [0.133443,20270102,"Virtual Network","Standard IPv4 Static Public IP","CNY"],
                [0.01,20270102,"Bandwidth","Standard Data Transfer Out","CNY"],
                [0.31,20270102,"Storage","LRS Disk","CNY"]
            ]
        }});
        let bill = parse_daily_cost(&cost, cycle).unwrap();
        assert!((bill.charges.public_ip - 1.76100279).abs() < 1e-9);
        assert!((bill.charges.bandwidth - 0.01035646).abs() < 1e-9);
        assert_eq!(bill.charges.other, 0.31);
        assert_eq!(bill.charges.standard_egress, 0.01);
        assert_eq!(bill.completed.other, 0.0);
        assert_eq!(bill.completed.standard_egress, 0.0);
        assert_eq!(bill.completed.public_ip, 1.62755979);
        let sum = bill.charges.public_ip + bill.charges.bandwidth + bill.charges.other;
        assert!((bill.totals.total().unwrap() - sum).abs() < 1e-9);

        let sample = serde_json::json!({"value":[
            {"properties":{"date":"2027-01-01","meterName":"Standard IPv4 Static Public IP",
                "quantity":24.0,"costInBillingCurrency":0.80064,"unitOfMeasure":"1 Hour"}},
            {"properties":{"date":"2027-01-01","meterName":"Standard IPv4 Static Public IP",
                "quantity":24.786,"costInBillingCurrency":0.82686096,"unitOfMeasure":"1 Hour"}},
            {"properties":{"date":"2027-01-01","meterName":"Premium Disk","quantity":1.0,"cost":3.0}},
            {"properties":{"date":"2027-01-02","meterName":"Standard IPv4 Static Public IP",
                "quantity":1.0,"costInBillingCurrency":7.0,"unitOfMeasure":"1 Hour"}}
        ]});
        let usage = parse_usage_details_insights(&sample, cycle, 100.0).unwrap();
        let rate = usage.ip_hourly_rate.unwrap();
        assert!((rate - 0.03336).abs() < 0.000001);
        let ips = public_ip_inventory(&serde_json::json!([
            {"publicIPAddressVersion":"IPv4","publicIPAllocationMethod":"Static","ipAddress":"192.0.2.1","ipConfiguration":{}},
            {"publicIPAddressVersion":"IPv4","publicIPAllocationMethod":"Static","ipAddress":"192.0.2.2"},
            {"publicIPAddressVersion":"IPv6","publicIPAllocationMethod":"Static","ipAddress":"2001:db8::1"},
            {"publicIPAddressVersion":"IPv4","publicIPAllocationMethod":"Dynamic","ipAddress":"192.0.2.3"}
        ]).as_array().unwrap());
        assert_eq!(ips.allocated, 2);
        assert_eq!(ips.unbound, 1);
        let charge = |count| project_ip_charges(cycle, bill.completed.public_ip, bill.totals.through, rate, count);
        assert_eq!(charge(2), 49.67);
        assert_eq!(charge(1), 25.65);
        assert_eq!(charge(0), 1.63);
    }

    #[test]
    fn partial_days_are_visible_but_excluded_from_daily_averages() {
        let cycle = BillingCycle::new(NaiveDate::from_ymd_opt(2027, 1, 4).unwrap(), 1);
        let monitor = serde_json::json!({"value":[{"timeseries":[{"data":[
            {"timeStamp":"2026-12-31T00:00:00Z","total":1073741824},
            {"timeStamp":"2027-01-01T00:00:00Z","total":1073741824},
            {"timeStamp":"2027-01-02T00:00:00Z","total":0},
            {"timeStamp":"2027-01-03T00:00:00Z","total":null},
            {"timeStamp":"2027-01-04T00:00:00Z","total":1073741824}
        ]}]}]});
        let traffic = outbound_gb(&monitor, cycle).unwrap();
        assert_eq!(traffic.total(), Some(2.0));
        assert_eq!(traffic.today, Some(1.0));
        assert_eq!(traffic.before_today, Some(1.0));
        assert_eq!(traffic.through, NaiveDate::from_ymd_opt(2027, 1, 2));

        let usage = serde_json::json!({"value":[
            {"properties":{"date":"2027-01-04","cost":0.13}},
            {"properties":{"date":"2027-01-01T00:00:00Z","cost":1.63}},
            {"properties":{"usageStart":"2026-12-31","cost":5.0}}
        ]});
        let ins = parse_usage_details_insights(&usage, cycle, 100.0).unwrap();
        assert_eq!(ins.bill.totals.before_today, Some(1.63));
        assert_eq!(ins.bill.totals.today, Some(0.13));
        assert_eq!(ins.bill.totals.through, Some(cycle.start));
        assert_eq!(ins.ip_hourly_rate, None);

        let cost = serde_json::json!({"properties":{
            "columns":[{"name":"UsageDate"},{"name":"Cost"},{"name":"Currency"},{"name":"MeterCategory"},{"name":"Meter"}],
            "rows":[[20270101,1.63,"CNY","Virtual Network","Standard IPv4 Static Public IP"],[20270104,0.13,"CNY","Virtual Network","Standard IPv4 Static Public IP"],[20261231,9.8,"CNY","Virtual Network","Standard IPv4 Static Public IP"]]
        }});
        let daily = parse_daily_cost(&cost, cycle).unwrap().totals;
        assert_eq!(parse_daily_cost(&cost, cycle).unwrap().currency, "CNY");
        assert_eq!(daily, ins.bill.totals);
        assert!((daily.total().unwrap() - 1.76).abs() < 1e-9);
        let first = BillingCycle::new(cycle.start, 1);
        let first_traffic = outbound_gb(&monitor, first).unwrap();
        assert_eq!(first_traffic.total(), Some(1.0));
        assert!(first_traffic.through.is_none());
        let first_cost = parse_daily_cost(&cost, first).unwrap().totals;
        assert_eq!(first_cost.today, Some(1.63));
        assert!(first_cost.through.is_none());
        assert_eq!(parse_usage_details_insights(&usage, first, 100.0).unwrap().bill.totals, first_cost);
    }

    #[test]
    fn daily_cost_separates_zero_unreported_and_refunds() {
        let cycle = BillingCycle::new(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(), 1);
        let mut cost = serde_json::json!({"properties":{
            "columns":[{"name":"Cost"},{"name":"UsageDate"},{"name":"Currency"},{"name":"MeterCategory"},{"name":"Meter"}],
            "rows":[[1.62791625348535,20270101,"CNY","Virtual Network","Standard IPv4 Static Public IP"]]
        }});
        let prior_only = parse_daily_cost(&cost, cycle).unwrap().totals;
        assert_eq!(prior_only.today, None);
        assert_eq!(prior_only.total(), prior_only.before_today);
        cost["properties"]["rows"].as_array_mut().unwrap().push(serde_json::json!([0.0,20270102,"CNY","Virtual Network","Standard IPv4 Static Public IP"]));
        let zero = parse_daily_cost(&cost, cycle).unwrap().totals;
        assert_eq!(zero.today, Some(0.0));
        cost["properties"]["rows"][1] = serde_json::json!([0.133444718025684,20270102,"CNY","Virtual Network","Standard IPv4 Static Public IP"]);
        let current = parse_daily_cost(&cost, cycle).unwrap().totals;
        assert_eq!((current.total().unwrap() * 100.0).round(), 176.0);
        cost["properties"]["rows"].as_array_mut().unwrap().push(serde_json::json!([-0.04,20270102,"CNY","Virtual Network","Standard IPv4 Static Public IP"]));
        let refund = parse_daily_cost(&cost, cycle).unwrap().totals;
        assert_eq!((refund.total().unwrap() * 100.0).round(), 172.0);
        assert_eq!(refund.before_today, prior_only.before_today);

        let usage = serde_json::json!({"value":[
            {"properties":{"date":"2027-01-01","cost":1.63}},
            {"properties":{"date":"2027-01-02","cost":0.13}}
        ]});
        let info = parse_usage_details_insights(&usage, cycle, 100.0).unwrap();
        assert!(info.ip_hourly_rate.is_none());
    }

    #[test]
    fn test_parse_usage_details_insights_student_115g_and_real_rates() {
        let sample = serde_json::json!({
            "value": [
                {
                    "properties": {
                        "date": "2026-12-01T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out - Free",
                        "quantity": 15.0,
                        "unitPrice": 0.0,
                        "costInBillingCurrency": 0.0,
                        "billingCurrencyCode": "CNY"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-10T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out",
                        "quantity": 100.0,
                        "unitPrice": 0.0,
                        "costInBillingCurrency": 0.0,
                        "billingCurrencyCode": "CNY"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-26T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out",
                        "quantity": 11.949,
                        "unitPrice": 0.12,
                        "costInBillingCurrency": 9.556,
                        "billingCurrencyCode": "CNY"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-01T00:00:00Z",
                        "meterCategory": "Virtual Network",
                        "meterName": "Standard IPv4 Static Public IP",
                        "quantity": 24.0,
                        "unitPrice": 0.005,
                        "costInBillingCurrency": 0.80,
                        "billingCurrencyCode": "CNY"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-10T00:00:00Z",
                        "meterCategory": "Virtual Network",
                        "meterName": "Standard IPv4 Static Public IP",
                        "quantity": 24.0,
                        "unitPrice": 0.005,
                        "costInBillingCurrency": 0.80,
                        "billingCurrencyCode": "CNY"
                    }
                }
            ]
        });

        let ins = parse_usage_details_insights(&sample, december_cycle(), 100.0).unwrap();
        assert_eq!(ins.bill.currency, "CNY");
        assert_eq!(ins.detected_free_gb, Some(115.0));
        assert!((ins.egress_unit_price_usd.unwrap() - 0.12).abs() < 1e-4);
        assert!((ins.egress_unit_price_billing.unwrap() - 0.7997).abs() < 1e-3);
        assert_eq!(ins.ip_hourly_rate, Some(0.8 / 24.0));
    }

    #[test]
    fn test_parse_usage_details_mid_month_extra_free_spilled_to_100g() {
        let sample = serde_json::json!({
            "value": [
                {
                    "properties": {
                        "date": "2026-12-02T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out - Free",
                        "quantity": 15.0,
                        "unitPrice": 0.0,
                        "costInBillingCurrency": 0.0,
                        "billingCurrencyCode": "USD"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-05T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out",
                        "quantity": 22.0,
                        "unitPrice": 0.0,
                        "costInBillingCurrency": 0.0,
                        "billingCurrencyCode": "USD"
                    }
                }
            ]
        });
        let ins = parse_usage_details_insights(&sample, december_cycle(), 100.0).unwrap();
        assert_eq!(ins.detected_free_gb, Some(115.0));
        assert_eq!(ins.egress_unit_price_billing, None);
    }

    #[test]
    fn test_parse_usage_details_regular_100g_subscription() {
        let sample = serde_json::json!({
            "value": [
                {
                    "properties": {
                        "date": "2026-12-10T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out",
                        "quantity": 100.0,
                        "unitPrice": 0.0,
                        "costInBillingCurrency": 0.0,
                        "billingCurrencyCode": "USD"
                    }
                },
                {
                    "properties": {
                        "date": "2026-12-20T00:00:00Z",
                        "meterCategory": "Bandwidth",
                        "meterName": "Standard Data Transfer Out",
                        "quantity": 10.0,
                        "unitPrice": 0.087,
                        "costInBillingCurrency": 0.87,
                        "billingCurrencyCode": "USD"
                    }
                }
            ]
        });
        let ins = parse_usage_details_insights(&sample, december_cycle(), 100.0).unwrap();
        assert_eq!(ins.detected_free_gb, Some(100.0));
        assert!((ins.egress_unit_price_usd.unwrap() - 0.087).abs() < 1e-4);
        assert!((ins.egress_unit_price_billing.unwrap() - 0.087).abs() < 1e-4);
    }

    #[test]
    fn test_extract_mfa_required_tenant() {
        let sample = "Authentication failed against tenant 11112222-3333-4444-5555-666677778888 'Default Directory': SubError: basic_action V2Error: invalid_grant AADSTS50076: you must use multi-factor authentication to access '797f4846-ba00-4fd7-ba43-dac1f8f63013'. Trace ID: aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee\nIf you need to access subscriptions in the following tenants, please use `az login --tenant TENANT_ID`.\n11112222-3333-4444-5555-666677778888 'Default Directory'\nNo subscriptions found for user@example.com.";
        assert_eq!(
            extract_mfa_required_tenant(sample),
            Some("11112222-3333-4444-5555-666677778888".into())
        );

        let hint_only = "If you need to access subscriptions in the following tenants, please use `az login --tenant TENANT_ID`.\na1b2c3d4-e5f6-1111-2222-333344445555 '默认目录'\n";
        assert_eq!(
            extract_mfa_required_tenant(hint_only),
            Some("a1b2c3d4-e5f6-1111-2222-333344445555".into())
        );

        let regular_err = "No subscriptions found for user@example.com.";
        assert_eq!(extract_mfa_required_tenant(regular_err), None);
    }
}
