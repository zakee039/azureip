use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_VALUE_NAME: &str = "AzureIPGuard";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AzureTargetConfig {
    pub subscription_id: String,
    pub subscription_name: String,
    pub resource_group: String,
    pub vm_name: String,
    pub nic_name: String,
    pub ip_config_name: String,
    pub pip_name: String,
    pub pip_prefix: String,
    pub location: String,
    pub sku_name: String,
    pub sku_tier: String,
    pub zones: Vec<String>,
    pub last_known_ip: String,
}

impl Default for AzureTargetConfig {
    fn default() -> Self {
        Self {
            subscription_id: String::new(),
            subscription_name: String::new(),
            resource_group: String::new(),
            vm_name: String::new(),
            nic_name: String::new(),
            ip_config_name: String::new(),
            pip_name: String::new(),
            pip_prefix: String::new(),
            location: String::new(),
            sku_name: "Standard".into(),
            sku_tier: "Regional".into(),
            zones: Vec::new(),
            last_known_ip: String::new(),
        }
    }
}

impl AzureTargetConfig {
    pub fn is_configured(&self) -> bool {
        !self.resource_group.trim().is_empty() && !self.vm_name.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClashSyncConfig {
    pub enabled: bool,
    pub verge_dir: String,
    pub node_name: String,
    pub sync_extra_profiles: bool,
    pub reload_via_pipe: bool,
    pub close_stale_connections: bool,
    pub http_controller_url: String,
    pub http_controller_secret: String,
}

impl Default for ClashSyncConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            verge_dir: default_clash_verge_dir(),
            node_name: String::new(),
            sync_extra_profiles: true,
            reload_via_pipe: true,
            close_stale_connections: true,
            http_controller_url: String::new(),
            http_controller_secret: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BillingConfig {
    pub free_traffic_gb: f64,        // default 100.0
    pub fixed_monthly_cost_usd: f64, // default 3.65 (Standard Static IP $0.005/h * 730h), converted by Azure official FX rate
    pub refresh_interval_hours: u32, // 1 | 4 | 12 | 24 | 72
    pub manual_balance: Option<f64>, // calibrated balance fallback in native billing currency
    pub expiry_date: String,         // YYYY-MM-DD fallback
    pub traffic_billing_day: u32,    // 1..=28, default 1
}

impl Default for BillingConfig {
    fn default() -> Self {
        Self {
            free_traffic_gb: 100.0,
            fixed_monthly_cost_usd: 3.65,
            refresh_interval_hours: 4,
            manual_balance: None,
            expiry_date: String::new(),
            traffic_billing_day: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BillingSnapshot {
    pub traffic_used_gb: Option<f64>,
    pub traffic_free_gb: f64,
    pub traffic_source: String, // "monitor" | "none"
    pub month_cost: Option<f64>,
    pub fixed_cost: f64,
    pub fixed_cost_source: String, // "fx_converted" | "usd"
    pub cost_source: String,       // "cost_api" | "usage_api" | "estimated" | "none"
    pub balance: Option<f64>,
    pub balance_source: String, // "azure_api" | "calibrated" | "none"
    pub expiry_date: String,
    pub expiry_source: String, // "azure_api" | "config" | "none"
    pub currency_symbol: String,
    pub raw_currency: String,
    pub exchange_rate: f64, // official USD -> billingCurrency rate from Azure balanceSummary (1.0 if USD)
    pub updated_at: String,
    pub updated_epoch: i64, // unix seconds for cross-restart interval scheduling
    pub status_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub azure_direct_proxy: String,
    pub azure_tenant: String,
    pub probe_mode: String, // "clash_node" | "proxy_port"
    pub probe_url: String,
    pub probe_proxy_url: String,
    pub probe_timeout_ms: u64,
    pub baseline_check_enabled: bool,
    pub baseline_url: String,
    pub swap_strategy: String, // "delete_first" | "create_first"
    pub retry_if_same_ip: bool,
    pub watchdog_interval_min: u32, // 0, 1, 2, 5, 10, 30
    pub auto_rotate_hours: u32,     // 0 (off), 4, 12, 24, 72, 168 (unconditional scheduled IP rotation)
    pub last_rotate_epoch: i64,     // unix timestamp of last swap / timer anchor for scheduled rotation
    pub retry_count: u32,
    pub retry_delay_sec: u64,
    pub cooldown_min: u32,
    pub max_swaps_per_day: u32,
    pub azure_target: AzureTargetConfig,
    pub clash: ClashSyncConfig,
    pub billing: BillingConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            azure_direct_proxy: "http://127.0.0.1:7889".into(),
            azure_tenant: String::new(),
            probe_mode: "clash_node".into(),
            probe_url: "http://www.gstatic.com/generate_204".into(),
            probe_proxy_url: "http://127.0.0.1:7888".into(),
            probe_timeout_ms: 5000,
            baseline_check_enabled: true,
            baseline_url: "http://connect.rom.miui.com/generate_204".into(),
            swap_strategy: "delete_first".into(),
            retry_if_same_ip: true,
            watchdog_interval_min: 0,
            auto_rotate_hours: 0,
            last_rotate_epoch: 0,
            retry_count: 2,
            retry_delay_sec: 10,
            cooldown_min: 5,
            max_swaps_per_day: 6,
            azure_target: AzureTargetConfig::default(),
            clash: ClashSyncConfig::default(),
            billing: BillingConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwapHistoryItem {
    pub timestamp: String,
    pub trigger: String, // "watchdog" | "manual"
    pub old_ip: String,
    pub new_ip: String,
    pub old_pip_name: String,
    pub new_pip_name: String,
    pub old_pip_deleted: bool,
    pub clash_synced: bool,
    pub verify_latency_ms: Option<u64>,
    pub success: bool,
    pub message: String,
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let dir = base.join("AzureIPGuard");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn default_clash_verge_dir() -> String {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let p = PathBuf::from(appdata).join("io.github.clash-verge-rev.clash-verge-rev");
        return p.to_string_lossy().to_string();
    }
    String::new()
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn history_path() -> PathBuf {
    app_data_dir().join("history.json")
}

pub fn billing_cache_path() -> PathBuf {
    app_data_dir().join("billing-cache.json")
}

pub fn load_billing_cache(cfg: &BillingConfig) -> BillingSnapshot {
    let mut snap = fs::read_to_string(billing_cache_path())
        .ok()
        .and_then(|s| serde_json::from_str::<BillingSnapshot>(&s).ok())
        .unwrap_or_default();
    apply_billing_config_defaults(&mut snap, cfg);
    snap
}

pub fn save_billing_cache(snap: &BillingSnapshot) {
    if let Ok(json) = serde_json::to_string_pretty(snap) {
        let _ = fs::write(billing_cache_path(), json);
    }
}

pub fn currency_code_to_symbol(code: &str) -> String {
    match code.trim().to_ascii_uppercase().as_str() {
        "CNY" | "RMB" | "JPY" => "¥".into(),
        "USD" => "$".into(),
        "EUR" => "€".into(),
        "GBP" => "£".into(),
        "HKD" => "HK$".into(),
        "TWD" => "NT$".into(),
        "" => "$".into(),
        other => other.to_string(),
    }
}

pub fn apply_billing_config_defaults(snap: &mut BillingSnapshot, cfg: &BillingConfig) {
    if snap.raw_currency.trim().is_empty() {
        snap.raw_currency = "USD".into();
    }
    snap.currency_symbol = currency_code_to_symbol(&snap.raw_currency);
    snap.traffic_free_gb = if cfg.free_traffic_gb > 0.0 {
        cfg.free_traffic_gb
    } else {
        100.0
    };
    let fx = if snap.exchange_rate > 0.0 {
        snap.exchange_rate
    } else if snap.raw_currency.eq_ignore_ascii_case("USD") {
        1.0
    } else if snap.raw_currency.eq_ignore_ascii_case("CNY") {
        7.0
    } else {
        1.0
    };
    let base_usd = cfg.fixed_monthly_cost_usd.max(0.0);
    snap.fixed_cost = (base_usd * fx * 100.0).round() / 100.0;
    snap.fixed_cost_source = if snap.raw_currency.eq_ignore_ascii_case("USD") {
        "usd".into()
    } else {
        "fx_converted".into()
    };
    if snap.balance_source != "azure_api" {
        snap.balance = cfg.manual_balance;
        snap.balance_source = if cfg.manual_balance.is_some() {
            "calibrated".into()
        } else {
            "none".into()
        };
    }
    if snap.expiry_source != "azure_api" {
        snap.expiry_date = cfg.expiry_date.trim().to_string();
        snap.expiry_source = if snap.expiry_date.is_empty() {
            "none".into()
        } else {
            "config".into()
        };
    }
}

pub fn runtime_log_path() -> PathBuf {
    app_data_dir().join("runtime.log")
}

pub fn append_runtime_log_line(line: &str) {
    let p = runtime_log_path();
    if let Ok(meta) = fs::metadata(&p) {
        if meta.len() > 1024 * 1024 {
            if let Ok(content) = fs::read_to_string(&p) {
                let mut keep_from = content.len().saturating_sub(256 * 1024);
                while keep_from < content.len() && !content.is_char_boundary(keep_from) {
                    keep_from += 1;
                }
                let slice = &content[keep_from..];
                let _ = fs::write(&p, slice);
            }
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&p) {
        use std::io::Write;
        let _ = writeln!(f, "{}", line);
    }
}

pub fn load_recent_runtime_logs(max_lines: usize) -> Vec<String> {
    let p = runtime_log_path();
    let Ok(content) = fs::read_to_string(&p) else {
        return Vec::new();
    };
    let all: Vec<String> = content.lines().map(str::to_string).collect();
    if all.len() <= max_lines {
        all
    } else {
        all[all.len() - max_lines..].to_vec()
    }
}

pub fn load_config() -> AppConfig {
    let p = config_path();
    let mut cfg = fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<AppConfig>(&s).ok())
        .unwrap_or_default();

    if cfg.clash.verge_dir.trim().is_empty() {
        cfg.clash.verge_dir = default_clash_verge_dir();
    }
    if cfg.probe_url.trim().is_empty() {
        cfg.probe_url = "http://www.gstatic.com/generate_204".into();
    }
    if cfg.baseline_url.trim().is_empty() {
        cfg.baseline_url = "http://connect.rom.miui.com/generate_204".into();
    }
    if cfg.probe_timeout_ms < 1000 {
        cfg.probe_timeout_ms = 5000;
    }
    if cfg.retry_delay_sec < 3 {
        cfg.retry_delay_sec = 10;
    }
    if cfg.max_swaps_per_day == 0 {
        cfg.max_swaps_per_day = 6;
    }
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败: {}", e))?;
    fs::write(&p, json).map_err(|e| format!("写入配置失败: {}", e))
}

const MAX_HISTORY_ITEMS: usize = 10;

pub fn load_history() -> Vec<SwapHistoryItem> {
    let p = history_path();
    let mut list = fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<SwapHistoryItem>>(&s).ok())
        .unwrap_or_default();
    if list.len() > MAX_HISTORY_ITEMS {
        list.truncate(MAX_HISTORY_ITEMS);
    }
    list
}

pub fn append_history(item: SwapHistoryItem) -> Vec<SwapHistoryItem> {
    let mut list = load_history();
    list.insert(0, item);
    if list.len() > MAX_HISTORY_ITEMS {
        list.truncate(MAX_HISTORY_ITEMS);
    }
    let p = history_path();
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = fs::write(p, json);
    }
    list
}

pub fn clear_history() -> Result<(), String> {
    let p = history_path();
    if p.exists() {
        fs::remove_file(&p).map_err(|e| format!("清空历史失败: {}", e))?;
    }
    Ok(())
}

pub fn is_autostart_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) {
        return key.get_value::<String, _>(AUTOSTART_VALUE_NAME).is_ok();
    }
    false
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey_with_flags(RUN_KEY_PATH, KEY_WRITE)
        .map_err(|e| format!("无法打开注册表启动项: {}", e))?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败: {}", e))?;
        let val = format!("\"{}\" --background", exe.display());
        key.set_value(AUTOSTART_VALUE_NAME, &val)
            .map_err(|e| format!("写入开机自启失败: {}", e))?;
    } else {
        let _ = key.delete_value(AUTOSTART_VALUE_NAME);
    }
    Ok(())
}

pub fn open_directory(path: &Path) -> Result<(), String> {
    if !path.exists() {
        let _ = fs::create_dir_all(path);
    }
    Command::new("explorer.exe")
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("无法打开目录: {}", e))?;
    Ok(())
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("仅允许打开 HTTP/HTTPS 链接".into());
    }
    Command::new("cmd.exe")
        .args(["/C", "start", "", trimmed])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("打开浏览器失败: {}", e))?;
    Ok(())
}

pub fn create_desktop_shortcut() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {}", e))?;
    let exe_str = exe.to_string_lossy().replace('\'', "''");
    let work_dir = exe
        .parent()
        .map(|p| p.to_string_lossy().replace('\'', "''"))
        .unwrap_or_default();

    let script = format!(
        r#"$desk = [Environment]::GetFolderPath('Desktop');
$lnk = Join-Path $desk 'AzureIP Guard.lnk';
if (Test-Path $lnk) {{ Write-Output 'EXISTS'; exit 0 }}
$ws = New-Object -ComObject WScript.Shell;
$sc = $ws.CreateShortcut($lnk);
$sc.TargetPath = '{exe}';
$sc.WorkingDirectory = '{wd}';
$sc.IconLocation = '{exe},0';
$sc.Description = 'AzureIP Guard';
$sc.Save();
Write-Output 'CREATED';"#,
        exe = exe_str,
        wd = work_dir
    );

    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("创建桌面快捷方式失败: {}", e))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "创建桌面快捷方式失败".into()
        } else {
            err
        });
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text == "EXISTS" {
        Ok("桌面快捷方式已存在".into())
    } else {
        Ok("已在桌面创建 AzureIP Guard 快捷方式".into())
    }
}
