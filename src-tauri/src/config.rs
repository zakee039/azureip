use chrono::{Datelike, Months, NaiveDate, Utc};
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

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClashSyncConfig {
    pub enabled: bool,
    pub verge_dir: String,
    pub node_name: String,
    pub sync_extra_profiles: bool,
    #[serde(default = "default_true")]
    pub sync_same_ip_nodes: bool,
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
            sync_same_ip_nodes: true,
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

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct BillCharges {
    pub public_ip: f64,
    pub bandwidth: f64,
    pub other: f64,
    // Subset of bandwidth subject to the standard outbound allowance.
    pub standard_egress: f64,
}

impl BillCharges {
    fn outside_allowance(&self) -> f64 {
        self.other + self.bandwidth - self.standard_egress
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PublicIpInventory {
    pub allocated: u32,
    pub unbound: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BillingSnapshot {
    pub subscription_id: String,
    pub traffic_used_gb: Option<f64>,
    pub traffic_before_today_gb: Option<f64>,
    pub traffic_today_gb: Option<f64>,
    pub traffic_free_gb: f64,
    pub traffic_free_source: String, // "azure_api" | "config"
    pub traffic_source: String,      // "monitor" | "none"
    pub month_cost: Option<f64>,
    pub cost_before_today: Option<f64>,
    pub cost_today: Option<f64>,
    pub charges: Option<BillCharges>,
    pub charges_before_today: Option<BillCharges>,
    pub public_ips: Option<PublicIpInventory>,
    pub ip_hourly_rate: Option<f64>,
    pub fixed_cost: f64,
    pub fixed_cost_source: String,   // "azure_api" | "fx_converted" | "usd"
    pub cost_source: String,         // "cost_api" | "usage_api" | "none"
    pub egress_unit_price: f64,      // effective per-GB excess egress price in native billing currency
    pub egress_unit_price_usd: f64,  // USD reference per-GB excess egress price
    pub egress_price_source: String, // "azure_api" | "official_rate"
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
    pub cycle_start: Option<NaiveDate>,
    pub cycle_days: u32,
    pub cost_through: Option<NaiveDate>,
    pub traffic_through: Option<NaiveDate>,
    pub cycle_elapsed_days: u32,
    pub traffic_elapsed_days: u32,
    pub remaining_days: Option<i64>,
    pub projected_month_traffic_gb: Option<f64>,
    pub budget_monthly_traffic_gb: Option<f64>,
    pub projected_month_cost: Option<f64>,
    pub cost_projection_mode: String, // "tiered" | "baseline" | "none"
    pub dynamic_monthly_budget: Option<f64>,
    pub estimated_runway_days: Option<i64>,
    pub estimated_exhaust_date: String,
    pub cost_level: String,   // "none" | "normal" | "warn" | "bad"
    pub cost_overspeed: bool, // true when elapsed_days >= 3 && projected_month_cost > dynamic_monthly_budget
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
            azure_direct_proxy: String::new(),
            azure_tenant: String::new(),
            probe_mode: "clash_node".into(),
            probe_url: "http://www.gstatic.com/generate_204".into(),
            probe_proxy_url: String::new(),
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

pub fn official_egress_usd_per_gb(location: &str) -> f64 {
    let loc = location.trim().to_ascii_lowercase().replace([' ', '-', '_'], "");
    if loc.is_empty() {
        return 0.12;
    }
    // Zone 3 (South America)
    if ["brazil", "chile", "mexico"].iter().any(|k| loc.contains(k)) {
        return 0.181;
    }
    // Zone 2 (Asia-Pacific, Middle East, Africa — checked before "us" so "australia" stays Zone 2)
    if [
        "japan",
        "asia",
        "korea",
        "australia",
        "newzealand",
        "india",
        "singapore",
        "hongkong",
        "taiwan",
        "malaysia",
        "indonesia",
        "uae",
        "qatar",
        "israel",
        "southafrica",
    ]
    .iter()
    .any(|k| loc.contains(k))
    {
        return 0.12;
    }
    // Zone 1 (North America & Europe)
    if [
        "us",
        "canada",
        "europe",
        "uk",
        "france",
        "germany",
        "sweden",
        "norway",
        "switzerland",
        "poland",
        "italy",
        "spain",
        "austria",
    ]
    .iter()
    .any(|k| loc.contains(k))
    {
        return 0.087;
    }
    0.12
}

pub fn load_billing_cache(cfg: &BillingConfig, location: &str) -> BillingSnapshot {
    let mut snap = fs::read_to_string(billing_cache_path())
        .ok()
        .and_then(|s| serde_json::from_str::<BillingSnapshot>(&s).ok())
        .unwrap_or_default();
    apply_billing_config_defaults(&mut snap, cfg, location);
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

pub fn apply_billing_config_defaults(snap: &mut BillingSnapshot, cfg: &BillingConfig, location: &str) {
    if snap.raw_currency.trim().is_empty() {
        snap.raw_currency = "USD".into();
    }
    snap.currency_symbol = currency_code_to_symbol(&snap.raw_currency);
    if snap.traffic_free_source != "azure_api" || snap.traffic_free_gb <= 0.0 {
        snap.traffic_free_gb = if cfg.free_traffic_gb > 0.0 {
            cfg.free_traffic_gb
        } else {
            100.0
        };
        snap.traffic_free_source = "config".into();
    }
    let fx = if snap.exchange_rate > 0.0 {
        snap.exchange_rate
    } else if snap.raw_currency.eq_ignore_ascii_case("USD") {
        1.0
    } else if snap.raw_currency.eq_ignore_ascii_case("CNY") {
        7.0
    } else {
        1.0
    };
    // Earlier snapshots inferred a monthly fee from the entire invoice.
    if snap.month_cost.is_some() && snap.charges.is_none() {
        snap.updated_epoch = 0;
        snap.fixed_cost_source.clear();
    }
    if snap.fixed_cost_source != "azure_api" {
        let base_usd = cfg.fixed_monthly_cost_usd.max(0.0);
        snap.fixed_cost = (base_usd * fx * 100.0).round() / 100.0;
        snap.fixed_cost_source = if snap.raw_currency.eq_ignore_ascii_case("USD") {
            "usd".into()
        } else {
            "fx_converted".into()
        };
    }
    if snap.egress_price_source != "azure_api" || snap.egress_unit_price <= 0.0 {
        let usd_rate = official_egress_usd_per_gb(location);
        snap.egress_unit_price_usd = usd_rate;
        snap.egress_unit_price = (usd_rate * fx * 10000.0).round() / 10000.0;
        snap.egress_price_source = "official_rate".into();
    }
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
    recompute_billing_pace(snap, cfg);
}

fn parse_expiry_date(raw: &str) -> Option<NaiveDate> {
    let cleaned = raw.trim().replace('/', "-");
    let head = cleaned.split('T').next().unwrap_or(&cleaned).trim();
    let parts: Vec<&str> = head.split('-').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 3 {
        let y = parts[0].parse::<i32>().ok()?;
        let m = parts[1].parse::<u32>().ok()?;
        let d = parts[2].parse::<u32>().ok()?;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()
}

/// Azure Monitor daily buckets and usage records use UTC dates. The end is exclusive.
#[derive(Clone, Copy)]
pub struct BillingCycle {
    pub start: NaiveDate,
    pub today: NaiveDate,
    pub days: u32,
}

impl BillingCycle {
    pub fn new(today: NaiveDate, billing_day: u32) -> Self {
        let anchor = today.with_day(billing_day.clamp(1, 28)).unwrap();
        let start = if anchor > today { anchor - Months::new(1) } else { anchor };
        let days = (start + Months::new(1) - start).num_days() as u32;
        Self { start, today, days }
    }

    pub fn needs_refresh(&self, snapshot: &BillingSnapshot) -> bool {
        if snapshot.cycle_start != Some(self.start) {
            return true;
        }
        // Today's reported amounts cannot be reused as completed-day totals after UTC midnight.
        chrono::DateTime::from_timestamp(snapshot.updated_epoch, 0)
            .is_none_or(|date| date.date_naive() != self.today)
    }

    pub fn includes(&self, date: NaiveDate) -> bool {
        (self.start..self.today).contains(&date)
    }

    pub fn covered_days(&self, through: Option<NaiveDate>) -> u32 {
        through.filter(|date| self.includes(*date))
            .map(|date| (date - self.start).num_days() as u32 + 1)
            .unwrap_or(0)
    }

    fn project(&self, amount: Option<f64>, covered: u32) -> Option<f64> {
        let total = amount.filter(|value| value.is_finite() && covered > 0)?;
        let remaining = self.days - covered;
        Some(total + total / covered as f64 * remaining as f64)
    }
}

pub fn recompute_billing_pace_at(snap: &mut BillingSnapshot, cfg: &BillingConfig, today: NaiveDate) {
    let cycle = BillingCycle::new(today, cfg.traffic_billing_day);
    // Snapshots saved before the daily split lack a reliable projection baseline.
    let legacy = (snap.month_cost.is_some() && snap.cost_before_today.is_none() && snap.cost_today.is_none())
        || (snap.traffic_used_gb.is_some() && snap.traffic_before_today_gb.is_none() && snap.traffic_today_gb.is_none());
    if snap.cycle_start != Some(cycle.start) || legacy || snap.cost_source == "estimated" {
        snap.traffic_used_gb = None;
        snap.month_cost = None;
        snap.cost_before_today = None;
        snap.charges = None;
        snap.charges_before_today = None;
        snap.public_ips = None;
        snap.cost_today = None;
        snap.traffic_before_today_gb = None;
        snap.traffic_today_gb = None;
        snap.traffic_through = None;
        snap.cost_through = None;
        snap.traffic_source = "none".into();
        snap.cost_source = "none".into();
        snap.updated_epoch = 0;
        snap.updated_at.clear();
        snap.status_note.clear();
    }
    if snap.updated_epoch > 0 && cycle.needs_refresh(snap) {
        snap.cost_today = None;
        snap.traffic_today_gb = None;
        snap.month_cost = snap.cost_before_today;
        snap.charges = snap.charges_before_today;
        snap.traffic_used_gb = snap.traffic_before_today_gb;
    }
    snap.cycle_start = Some(cycle.start);
    snap.cycle_days = cycle.days;
    let traffic_elapsed = cycle.covered_days(snap.traffic_through);
    snap.traffic_elapsed_days = traffic_elapsed;
    let elapsed = cycle.covered_days(snap.cost_through);
    snap.cycle_elapsed_days = elapsed;

    let rem_days = parse_expiry_date(&snap.expiry_date).map(|exp| (exp - today).num_days());
    snap.remaining_days = rem_days;

    snap.dynamic_monthly_budget = match snap.balance {
        Some(bal) if bal.is_finite() => {
            if bal <= 0.0 {
                Some(0.0)
            } else {
                match rem_days {
                    Some(rem) if rem <= 0 => Some(0.0),
                    Some(rem) if rem < i64::from(cycle.days) => Some((bal * 100.0).round() / 100.0),
                    Some(rem) => Some(((bal / rem as f64) * f64::from(cycle.days) * 100.0).round() / 100.0),
                    None => None,
                }
            }
        }
        _ => None,
    };

    snap.projected_month_traffic_gb = cycle.project(snap.traffic_before_today_gb, traffic_elapsed)
        .map(|gb| (gb * 100.0).round() / 100.0);

    let effective_fx = if snap.raw_currency.eq_ignore_ascii_case("USD") {
        1.0
    } else if snap.exchange_rate > 0.0 {
        snap.exchange_rate
    } else if snap.raw_currency.eq_ignore_ascii_case("CNY") {
        7.0
    } else {
        1.0
    };
    let per_gb_cost = if snap.egress_unit_price > 0.0 && snap.egress_unit_price.is_finite() {
        snap.egress_unit_price
    } else {
        0.12 * effective_fx
    };
    let free_gb = if snap.traffic_free_gb > 0.0 {
        snap.traffic_free_gb
    } else if cfg.free_traffic_gb > 0.0 {
        cfg.free_traffic_gb
    } else {
        100.0
    };
    // Keep posted one-off charges once. Standard egress is already priced by
    // the allowance calculation and must not be counted again.
    let prior = snap.charges_before_today.unwrap_or_default();
    let base_cost = snap.fixed_cost.max(0.0) + prior.outside_allowance();
    snap.budget_monthly_traffic_gb = match snap.dynamic_monthly_budget {
        Some(c) if c.is_finite() => {
            if c <= 0.0 {
                Some(0.0)
            } else {
                let extra_budget = (c - base_cost).max(0.0);
                let extra_gb = if per_gb_cost > 0.0 {
                    extra_budget / per_gb_cost
                } else {
                    0.0
                };
                Some(((free_gb + extra_gb) * 10.0).round() / 10.0)
            }
        }
        _ => None,
    };

    // A free tier makes an average of the whole invoice misleading, especially
    // during IP rotations. Only charge for projected GB beyond the allowance.
    let projected_egress = snap.projected_month_traffic_gb
        .map(|gb| (gb - free_gb).max(0.0) * per_gb_cost);
    let projection = if let Some(egress) = projected_egress {
        snap.cost_projection_mode = "tiered".into();
        Some(base_cost + egress.max(prior.standard_egress))
    } else if elapsed > 0 && snap.cost_before_today.is_some() {
        snap.cost_projection_mode = "baseline".into();
        Some(base_cost + prior.standard_egress)
    } else {
        snap.cost_projection_mode = "none".into();
        None
    };
    snap.projected_month_cost = projection.map(|value| (value * 100.0).round() / 100.0);

    match (snap.balance, snap.projected_month_cost) {
        (Some(bal), Some(a)) if bal.is_finite() && a.is_finite() => {
            if bal <= 0.0 {
                snap.estimated_runway_days = Some(0);
                snap.estimated_exhaust_date = today.format("%Y-%m-%d").to_string();
            } else if a <= 0.01 {
                snap.estimated_runway_days = None;
                snap.estimated_exhaust_date.clear();
            } else {
                let daily_burn = a / f64::from(cycle.days);
                let days = (bal / daily_burn).floor().clamp(0.0, 36500.0) as i64;
                snap.estimated_runway_days = Some(days);
                snap.estimated_exhaust_date = today
                    .checked_add_days(chrono::Days::new(days as u64))
                    .map(|d| d.format("%Y-%m-%d").to_string())
                    .unwrap_or_default();
            }
        }
        _ => {
            snap.estimated_runway_days = None;
            snap.estimated_exhaust_date.clear();
        }
    }

    match (snap.month_cost, snap.projected_month_cost) {
        (Some(b), Some(a)) => {
            let over_budget = snap.dynamic_monthly_budget.is_some_and(|c| b > c);
            let fixed_ref = snap.fixed_cost.max(0.0) + 1.0;
            snap.cost_level = if over_budget {
                "bad".into()
            } else if a < fixed_ref {
                "normal".into()
            } else {
                "warn".into()
            };
            snap.cost_overspeed = elapsed >= 3 && snap.dynamic_monthly_budget.is_some_and(|c| a > c);
        }
        _ => {
            snap.cost_level = "none".into();
            snap.cost_overspeed = false;
        }
    }
}

pub fn recompute_billing_pace(snap: &mut BillingSnapshot, cfg: &BillingConfig) {
    recompute_billing_pace_at(snap, cfg, Utc::now().date_naive());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_snap(
        traffic_gb: Option<f64>,
        free_gb: f64,
        month_cost: Option<f64>,
        fixed_cost: f64,
        balance: Option<f64>,
        expiry: &str,
    ) -> BillingSnapshot {
        BillingSnapshot {
            traffic_used_gb: traffic_gb,
            traffic_before_today_gb: traffic_gb,
            cost_before_today: month_cost,
            traffic_free_gb: free_gb,
            month_cost,
            fixed_cost,
            balance,
            expiry_date: expiry.into(),
            raw_currency: "CNY".into(),
            exchange_rate: 6.66455,
            egress_unit_price: 0.7997,
            egress_unit_price_usd: 0.12,
            egress_price_source: "azure_api".into(),
            cost_source: "usage_api".into(),
            ..Default::default()
        }
    }

    fn through_yesterday(snap: &mut BillingSnapshot, cfg: &BillingConfig, today: NaiveDate) {
        snap.cycle_start = Some(BillingCycle::new(today, cfg.traffic_billing_day).start);
        snap.traffic_through = today.pred_opt();
        snap.cost_through = today.pred_opt();
        recompute_billing_pace_at(snap, cfg, today);
    }

    #[test]
    fn projections_follow_each_last_reported_day_and_real_period_length() {
        let cfg = BillingConfig::default();
        let mut snap = make_snap(Some(2.39), 115.0, Some(1.63), 24.11, None, "");
        let jan2 = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        through_yesterday(&mut snap, &cfg, jan2);
        assert_eq!(snap.projected_month_traffic_gb, Some(74.09));
        assert_eq!(snap.projected_month_cost, Some(24.11));

        // On Jan 4 traffic includes Jan 3, costs and their cached denominator still end Jan 1.
        let jan4 = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
        snap.traffic_through = jan4.pred_opt();
        snap.traffic_used_gb = Some(6.0);
        snap.traffic_before_today_gb = Some(6.0);
        recompute_billing_pace_at(&mut snap, &cfg, jan4);
        assert_eq!(snap.projected_month_traffic_gb, Some(62.0));
        assert_eq!(snap.projected_month_cost, Some(24.11));
        assert_eq!(snap.cycle_elapsed_days, 1);

        for (year, month, days) in [(2027, 2, 28), (2028, 2, 29), (2027, 4, 30), (2027, 12, 31)] {
            let date = NaiveDate::from_ymd_opt(year, month, days).unwrap();
            let mut s = make_snap(Some(2.0 * (days - 1) as f64), 115.0,
                Some((days - 1) as f64), days as f64, Some(100.0), "");
            through_yesterday(&mut s, &cfg, date);
            assert_eq!(s.projected_month_traffic_gb, Some(2.0 * days as f64));
            assert_eq!(s.projected_month_cost, Some(days as f64));
            assert_eq!(s.estimated_runway_days, Some(100));
        }
    }

    #[test]
    fn first_day_reports_current_totals_without_forecasting() {
        let cfg = BillingConfig::default();
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let mut snap = BillingSnapshot {
            cycle_start: Some(today),
            cost_today: Some(0.13),
            month_cost: Some(0.13),
            traffic_today_gb: Some(1.4),
            traffic_used_gb: Some(1.4),
            ..Default::default()
        };
        recompute_billing_pace_at(&mut snap, &cfg, today);
        assert_eq!(snap.traffic_used_gb, Some(1.4));
        assert_eq!(snap.month_cost, Some(0.13));
        assert_eq!(snap.projected_month_cost, None);
        assert_eq!(snap.projected_month_traffic_gb, None);
        assert_eq!(snap.cycle_elapsed_days, 0);
    }

    #[test]
    fn partial_today_changes_display_only() {
        let cfg = BillingConfig::default();
        let mut s = make_snap(Some(2.39), 115.0, Some(1.63), 24.11, None, "");
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        s.month_cost = Some(1.76);
        s.cost_today = Some(0.13);
        s.traffic_used_gb = Some(5.39);
        s.traffic_today_gb = Some(3.0);
        s.updated_epoch = today.and_hms_opt(10, 0, 0).unwrap().and_utc().timestamp();
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.month_cost, Some(1.76));
        assert_eq!(s.traffic_used_gb, Some(5.39));
        assert_eq!(s.projected_month_cost, Some(24.11));
        assert_eq!(s.projected_month_traffic_gb, Some(74.09));

        let tomorrow = today.succ_opt().unwrap();
        recompute_billing_pace_at(&mut s, &cfg, tomorrow);
        assert_eq!(s.cost_today, None);
        assert_eq!(s.traffic_today_gb, None);
        assert_eq!(s.month_cost, Some(1.63));
        assert!(BillingCycle::new(tomorrow, 1).needs_refresh(&s));
    }

    #[test]
    fn unavailable_bill_keeps_the_estimate_out_of_actual_spend() {
        let cfg = BillingConfig::default();
        let mut snap = make_snap(Some(2.0), 115.0, None, 24.30, Some(100.0), "");
        snap.cost_source = "none".into();
        through_yesterday(&mut snap, &cfg, NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert_eq!(snap.month_cost, None);
        assert_eq!(snap.projected_month_cost, Some(24.30));
    }

    #[test]
    fn custom_cycle_crosses_year_and_resets_on_billing_day() {
        let cfg = BillingConfig { traffic_billing_day: 15, ..Default::default() };
        let mut snap = make_snap(Some(18.0), 115.0, Some(18.0), 31.0, None, "");
        snap.cost_source = "cost_api".into();
        through_yesterday(&mut snap, &cfg, NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert_eq!(snap.cycle_elapsed_days, 18);
        assert_eq!(snap.projected_month_cost, Some(31.0));
        assert_eq!(snap.projected_month_traffic_gb, Some(31.0));
        recompute_billing_pace_at(&mut snap, &cfg, NaiveDate::from_ymd_opt(2027, 1, 15).unwrap());
        assert_eq!(snap.cycle_elapsed_days, 0);
        let start = snap.cycle_start.unwrap();
        snap.updated_epoch = start.and_hms_opt(10, 0, 0).unwrap().and_utc().timestamp();
        assert!(!BillingCycle::new(start, 15).needs_refresh(&snap));
        assert!(BillingCycle::new(start.succ_opt().unwrap(), 15).needs_refresh(&snap));
        assert_eq!(snap.projected_month_cost, None);
        assert_eq!(snap.projected_month_traffic_gb, None);
        assert!(!snap.cost_overspeed);
    }

    #[test]
    fn static_ip_charges_do_not_scale_with_day_one_spend() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let cfg = BillingConfig::default();
        let mut s = make_snap(
            Some(2.182311815), 115.0, Some(1.62791625), 25.65, Some(314.99), "2027-09-11",
        );
        s.charges_before_today = Some(BillCharges {
            public_ip: 1.62755979, bandwidth: 0.00035646, ..Default::default()
        });
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.projected_month_traffic_gb, Some(67.65));
        assert_eq!(s.projected_month_cost, Some(25.65));
        assert_eq!(s.cost_level, "normal");
        assert!(!s.cost_overspeed);
        s.fixed_cost = 49.67;
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.projected_month_cost, Some(49.67));
        assert_eq!(s.cost_level, "normal");
        assert!(!s.cost_overspeed);
    }

    #[test]
    fn standard_egress_applies_only_above_the_allowance() {
        let today = NaiveDate::from_ymd_opt(2027, 4, 16).unwrap();
        let cfg = BillingConfig::default();
        let mut s = make_snap(Some(57.5), 115.0, Some(12.0), 24.11, None, "");
        s.egress_unit_price = 0.8;
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.projected_month_traffic_gb, Some(115.0));
        assert_eq!(s.projected_month_cost, Some(24.11));
        s.traffic_before_today_gb = Some(58.0);
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.projected_month_traffic_gb, Some(116.0));
        assert_eq!(s.projected_month_cost, Some(24.91));
    }

    #[test]
    fn billed_egress_is_not_charged_twice_and_missing_metrics_do_not_multiply_spend() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let cfg = BillingConfig::default();
        let mut s = make_snap(Some(4.0), 115.0, Some(8.0), 24.11, None, "");
        s.charges_before_today = Some(BillCharges {
            public_ip: 0.8, bandwidth: 3.2, standard_egress: 2.0, other: 4.0,
        });
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.projected_month_cost, Some(36.51));
        s.traffic_before_today_gb = None;
        s.traffic_used_gb = None;
        s.traffic_through = None;
        recompute_billing_pace_at(&mut s, &cfg, today);
        assert_eq!(s.projected_month_cost, Some(31.31));
        assert_eq!(s.cost_projection_mode, "baseline");
    }

    #[test]
    fn test_cost_pace_normal_warn_overspeed_and_red() {
        let cfg = BillingConfig {
            traffic_billing_day: 1,
            ..Default::default()
        };
        let today = NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();

        let mut s = make_snap(Some(132.3), 115.0, Some(32.1), 24.12, Some(329.7), "2027-09-11");
        through_yesterday(&mut s, &cfg, today);
        assert_eq!(s.cycle_elapsed_days, 28);
        assert_eq!(s.traffic_elapsed_days, 28);
        assert_eq!(s.remaining_days, Some(256));
        assert_eq!(s.dynamic_monthly_budget, Some(39.92));
        assert_eq!(s.projected_month_traffic_gb, Some(146.48));
        assert_eq!(s.budget_monthly_traffic_gb, Some(134.8));
        assert_eq!(s.projected_month_cost, Some(49.29));
        assert_eq!(s.cost_projection_mode, "tiered");
        assert_eq!(s.cost_level, "warn");
        assert!(s.cost_overspeed);

        let mut s_ok = make_snap(Some(120.0), 115.0, Some(27.0), 24.12, Some(329.7), "2027-09-11");
        through_yesterday(&mut s_ok, &cfg, today);
        assert_eq!(s_ok.cost_level, "warn");
        assert!(!s_ok.cost_overspeed);

        let day20 = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let mut s_norm = make_snap(Some(50.0), 115.0, Some(14.0), 24.3, Some(330.4), "2027-09-11");
        through_yesterday(&mut s_norm, &cfg, day20);
        assert_eq!(s_norm.projected_month_cost, Some(24.3));
        assert_eq!(s_norm.cost_level, "normal");
        assert!(!s_norm.cost_overspeed);

        let day15 = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let mut s_fast = make_snap(Some(20.0), 115.0, Some(22.0), 24.3, Some(330.4), "2027-09-11");
        s_fast.charges_before_today = Some(BillCharges { other: 24.41, ..Default::default() });
        through_yesterday(&mut s_fast, &cfg, day15);
        assert_eq!(s_fast.cost_projection_mode, "tiered");
        assert_eq!(s_fast.projected_month_cost, Some(48.71));
        assert_eq!(s_fast.cost_level, "warn");
        assert!(s_fast.cost_overspeed);

        let mut s_red = make_snap(Some(10.0), 115.0, Some(12.0), 24.3, Some(10.0), "2027-01-18");
        through_yesterday(&mut s_red, &cfg, today);
        assert_eq!(s_red.remaining_days, Some(20));
        assert_eq!(s_red.dynamic_monthly_budget, Some(10.0));
        assert_eq!(s_red.cost_level, "bad");
        assert!(s_red.cost_overspeed);

        let day2 = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let mut s_early = make_snap(Some(10.0), 115.0, Some(4.0), 24.3, Some(330.4), "2027-09-11");
        through_yesterday(&mut s_early, &cfg, day2);
        assert_eq!(s_early.cycle_elapsed_days, 1);
        assert_eq!(s_early.cost_level, "warn");
        assert!(!s_early.cost_overspeed);

        let mut s_no_exp = make_snap(Some(132.3), 115.0, Some(99.0), 24.3, Some(330.4), "");
        through_yesterday(&mut s_no_exp, &cfg, today);
        assert_eq!(s_no_exp.dynamic_monthly_budget, None);
        assert_eq!(s_no_exp.cost_level, "warn");
        assert!(!s_no_exp.cost_overspeed);
    }

    #[test]
    fn test_official_egress_regional_rates() {
        assert!((official_egress_usd_per_gb("eastus") - 0.087).abs() < 1e-6);
        assert!((official_egress_usd_per_gb("westeurope") - 0.087).abs() < 1e-6);
        assert!((official_egress_usd_per_gb("japaneast") - 0.12).abs() < 1e-6);
        assert!((official_egress_usd_per_gb("australiaeast") - 0.12).abs() < 1e-6);
        assert!((official_egress_usd_per_gb("brazilsouth") - 0.181).abs() < 1e-6);
    }
}
