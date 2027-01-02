mod azure;
mod clash;
mod config;
mod ip_cleanup;
mod subscription;
mod updater;

use chrono::{Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder,
};

use azure::{
    AzureAccountInfo, AzureCliInfo, AzureSubscriptionItem, AzureVmItem, OrphanPipItem,
    VmNetworkInfo,
};
use clash::{ClashStatusInfo, ClashSyncResult, DirectPortOutcome, NodeMatchOutcome, ProbeResult};
use config::{AppConfig, AzureTargetConfig, BillingConfig, BillingSnapshot, ClashSyncConfig, SwapHistoryItem};
use updater::UpdateCheckResult;

const MAX_LOGS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogStatus {
    pub interval_min: u32,
    pub state: String, // off | unconfigured | running | probing | retrying | swapping | cooldown | campus_offline | tripped
    pub next_check_sec: u64,
    pub last_check_time: String,
    pub last_check_result: String,
    pub swaps_today: u32,
    pub max_swaps_per_day: u32,
    pub total_swaps: u32,
    pub consecutive_swap_failures: u32,
    pub auto_rotate_hours: u32,
    pub next_rotate_epoch: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardSnapshot {
    pub app_version: String,
    pub config: AppConfig,
    pub az_cli: AzureCliInfo,
    pub az_account: AzureAccountInfo,
    pub clash: ClashStatusInfo,
    pub billing: BillingSnapshot,
    pub last_probe: Option<ProbeResult>,
    pub last_sync: Option<ClashSyncResult>,
    pub watchdog: WatchdogStatus,
    pub autostart: bool,
    pub swapping: bool,
    pub installing_az: bool,
    pub refreshing_billing: bool,
    pub install_progress: String,
    pub last_swap_time: String,
    pub history_count: usize,
}

struct SharedState {
    config: AppConfig,
    az_cli: AzureCliInfo,
    az_account: AzureAccountInfo,
    clash: ClashStatusInfo,
    billing: BillingSnapshot,
    last_probe: Option<ProbeResult>,
    last_sync: Option<ClashSyncResult>,
    watchdog_state: String,
    next_check_at: Option<Instant>,
    cooldown_until: Option<Instant>,
    last_check_time: String,
    last_check_result: String,
    swaps_today_date: String,
    swaps_today: u32,
    total_swaps: u32,
    consecutive_swap_failures: u32,
    last_swap_time: String,
    install_progress: String,
    logs: VecDeque<String>,
}

struct AppState {
    inner: Arc<Mutex<SharedState>>,
    allow_exit: Arc<AtomicBool>,
    swapping: Arc<AtomicBool>,
    installing_az: Arc<AtomicBool>,
    refreshing_billing: Arc<AtomicBool>,
    active_login_pid: Arc<Mutex<Option<u32>>>,
}

fn push_log(inner: &Arc<Mutex<SharedState>>, level: &str, msg: &str) {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let line = format!("[{}] [{}] {}", ts, level, msg);
    config::append_runtime_log_line(&line);
    if let Ok(mut g) = inner.lock() {
        if g.logs.len() >= MAX_LOGS {
            g.logs.pop_front();
        }
        g.logs.push_back(line);
    }
}

fn sync_today_counter(g: &mut SharedState) {
    let today = Local::now().format("%Y-%m-%d").to_string();
    if g.swaps_today_date != today {
        g.swaps_today_date = today;
        g.swaps_today = 0;
    }
}

fn build_watchdog_status(g: &SharedState) -> WatchdogStatus {
    let next_check_sec = if g.config.watchdog_interval_min == 0 || g.watchdog_state == "tripped" {
        0
    } else if let Some(cd) = g.cooldown_until {
        cd.saturating_duration_since(Instant::now()).as_secs()
    } else if let Some(next) = g.next_check_at {
        next.saturating_duration_since(Instant::now()).as_secs()
    } else {
        0
    };

    let next_rotate_epoch = if g.config.auto_rotate_hours > 0 && g.config.last_rotate_epoch > 0 {
        g.config.last_rotate_epoch + (g.config.auto_rotate_hours as i64) * 3600
    } else {
        0
    };

    WatchdogStatus {
        interval_min: g.config.watchdog_interval_min,
        state: g.watchdog_state.clone(),
        next_check_sec,
        last_check_time: g.last_check_time.clone(),
        last_check_result: g.last_check_result.clone(),
        swaps_today: g.swaps_today,
        max_swaps_per_day: g.config.max_swaps_per_day,
        total_swaps: g.total_swaps,
        consecutive_swap_failures: g.consecutive_swap_failures,
        auto_rotate_hours: g.config.auto_rotate_hours,
        next_rotate_epoch,
    }
}

fn build_snapshot(state: &AppState) -> Result<DashboardSnapshot, String> {
    let g = state.inner.lock().map_err(|_| "状态锁异常")?;
    let history_count = config::load_history().len();
    Ok(DashboardSnapshot {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        config: g.config.clone(),
        az_cli: g.az_cli.clone(),
        az_account: g.az_account.clone(),
        clash: g.clash.clone(),
        billing: g.billing.clone(),
        last_probe: g.last_probe.clone(),
        last_sync: g.last_sync.clone(),
        watchdog: build_watchdog_status(&g),
        autostart: config::is_autostart_enabled(),
        swapping: state.swapping.load(Ordering::SeqCst),
        installing_az: state.installing_az.load(Ordering::SeqCst),
        refreshing_billing: state.refreshing_billing.load(Ordering::SeqCst),
        install_progress: g.install_progress.clone(),
        last_swap_time: g.last_swap_time.clone(),
        history_count,
    })
}

fn compute_idle_watchdog_state(
    cfg: &AppConfig,
    logged_in: bool,
    clash: &ClashStatusInfo,
) -> String {
    if cfg.watchdog_interval_min == 0 {
        "off".into()
    } else if !cfg.azure_target.is_configured() || !logged_in {
        "unconfigured".into()
    } else if cfg.probe_mode != "proxy_port"
        && (cfg.clash.node_name.trim().is_empty() || !clash.matched_node_in_active)
    {
        "unconfigured_clash".into()
    } else if cfg.probe_mode == "proxy_port" && cfg.probe_proxy_url.trim().is_empty() {
        "unconfigured_clash".into()
    } else {
        "running".into()
    }
}

fn is_watchdog_probe_ready(cfg: &AppConfig, clash: &ClashStatusInfo) -> bool {
    if cfg.probe_mode == "proxy_port" {
        !cfg.probe_proxy_url.trim().is_empty()
    } else {
        !cfg.clash.node_name.trim().is_empty() && clash.matched_node_in_active
    }
}

fn emit_state_changed(app: &AppHandle) {
    let _ = app.emit("state-updated", ());
}

static OPENING_MAIN_WINDOW: AtomicBool = AtomicBool::new(false);

fn open_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return;
    }
    if OPENING_MAIN_WINDOW
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let app_handle = app.clone();
    thread::spawn(move || {
        let res = WebviewWindowBuilder::new(&app_handle, "main", WebviewUrl::App("index.html".into()))
            .title("AzureIP Guard")
            .inner_size(412.0, 620.0)
            .min_inner_size(412.0, 620.0)
            .resizable(false)
            .maximizable(false)
            .center()
            .build();
        match res {
            Ok(win) => {
                let _ = win.show();
                let _ = win.set_focus();
            }
            Err(e) => {
                let st = app_handle.state::<AppState>();
                push_log(&st.inner, "ERROR", &format!("重建主窗口失败: {}", e));
            }
        }
        OPENING_MAIN_WINDOW.store(false, Ordering::SeqCst);
    });
}

/// Ensure a working Clash `DIRECT` proxy port exists for Azure CLI & baseline checks.
/// - Reuses the user's configured port if already reachable (zero edits).
/// - Otherwise detects an existing Clash `DIRECT` listener or auto-injects one into Clash Verge Rev
///   and hot-reloads Mihomo, then persists the port into config.
/// - Falls back gracefully to system direct (`""`) when Clash is not running.
fn ensure_direct_proxy_ready(app: &AppHandle, inner: &Arc<Mutex<SharedState>>) -> String {
    let cfg = match inner.lock() {
        Ok(g) => g.config.clone(),
        Err(_) => return String::new(),
    };

    let current = cfg.azure_direct_proxy.trim().to_string();
    if !current.is_empty() && clash::is_proxy_reachable(&current) {
        return current;
    }

    let status = clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
    if status.verge_found && status.mihomo_running {
        match clash::ensure_direct_listener(&cfg.clash) {
            Ok(out) => {
                let refreshed =
                    clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
                if let Ok(mut g) = inner.lock() {
                    g.config.azure_direct_proxy = out.proxy_url.clone();
                    let _ = config::save_config(&g.config);
                    g.clash = refreshed;
                }
                push_log(inner, "INFO", &out.message);
                emit_state_changed(app);
                return out.proxy_url;
            }
            Err(e) => {
                push_log(
                    inner,
                    "WARN",
                    &format!("自动配置 Clash 直连端口失败（回退系统直连）: {}", e),
                );
                return String::new();
            }
        }
    }

    // Clash not running & configured local port unreachable -> fall back to system direct for this call
    if !current.is_empty() && !clash::is_proxy_reachable(&current) {
        return String::new();
    }
    current
}

/// Ensure a dedicated Clash probe listener pinned to the matched Azure node when appropriate:
/// - Only runs when `clash.node_name` is confirmed present in the active Clash config and Mihomo is online.
/// - Preserves any existing user-customized reachable non-mixed proxy port unless `force` is true.
/// - Automatically injects/updates when `probe_proxy_url` is empty, unreachable, points to generic `mixed-port`,
///   or when `azureip-guard-probe` already exists pointing to an older node name.
fn ensure_node_probe_proxy_if_needed(
    app: &AppHandle,
    inner: &Arc<Mutex<SharedState>>,
    force: bool,
) -> Option<DirectPortOutcome> {
    let cfg = match inner.lock() {
        Ok(g) => g.config.clone(),
        Err(_) => return None,
    };
    let status = clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
    if !status.verge_found || !status.mihomo_running || !status.matched_node_in_active {
        return None;
    }

    let cur_probe = cfg.probe_proxy_url.trim().to_string();
    let generic_mixed = status
        .detected_mixed_port
        .map(|mp| format!("http://127.0.0.1:{}", mp))
        .unwrap_or_default();
    let cur_is_generic = !generic_mixed.is_empty() && cur_probe == generic_mixed;
    let cur_reachable = !cur_probe.is_empty() && clash::is_proxy_reachable(&cur_probe);

    // Check whether a managed `azureip-guard-probe` already exists pointing to a stale node
    let stale_managed = {
        let rt_path = std::path::PathBuf::from(&cfg.clash.verge_dir).join("clash-verge.yaml");
        std::fs::read_to_string(&rt_path)
            .ok()
            .and_then(|c| {
                clash::detect_listener_port_for_proxy(
                    &c,
                    cfg.clash.node_name.trim(),
                    Some("azureip-guard-probe"),
                )
            })
            .map(|(_, name, pr)| name == "azureip-guard-probe" && pr != cfg.clash.node_name.trim())
            .unwrap_or(false)
    };

    let should_inject = force || cur_probe.is_empty() || !cur_reachable || cur_is_generic || stale_managed;
    if !should_inject {
        return None;
    }

    match clash::ensure_node_probe_listener(&cfg.clash) {
        Ok(out) => {
            let refreshed =
                clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
            if let Ok(mut g) = inner.lock() {
                if force || cur_probe.is_empty() || !cur_reachable || cur_is_generic {
                    g.config.probe_proxy_url = out.proxy_url.clone();
                    let _ = config::save_config(&g.config);
                }
                g.clash = refreshed;
                if g.watchdog_state == "unconfigured_clash" || g.watchdog_state == "unconfigured" {
                    g.watchdog_state =
                        compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
                }
            }
            push_log(inner, "INFO", &out.message);
            emit_state_changed(app);
            Some(out)
        }
        Err(e) => {
            push_log(inner, "WARN", &format!("节点专用判定端口配置未完成: {}", e));
            None
        }
    }
}

fn execute_full_swap(
    app: &AppHandle,
    inner: &Arc<Mutex<SharedState>>,
    swapping_flag: &Arc<AtomicBool>,
    trigger: &str,
    force_even_if_stopped: bool,
) -> Result<String, String> {
    if swapping_flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("当前已有换 IP 任务正在执行中".into());
    }

    // Serialize swaps, idle retries and manual deletes. Never hold SharedState
    // across an Azure CLI call.
    let _ip_guard = ip_cleanup::IP_OPERATIONS.lock().unwrap_or_else(|e| e.into_inner());
    let effective_direct = ensure_direct_proxy_ready(app, inner);
    let cfg_snapshot = {
        let Ok(mut g) = inner.lock() else {
            swapping_flag.store(false, Ordering::SeqCst);
            return Err("状态锁异常".into());
        };
        g.watchdog_state = "swapping".into();
        let mut c = g.config.clone();
        if c.azure_target.subscription_id.is_empty() {
            c.azure_target.subscription_id.clone_from(&g.az_account.subscription_id);
        }
        c.azure_direct_proxy = effective_direct;
        c
    };
    emit_state_changed(app);

    let inner_log = inner.clone();
    let app_log = app.clone();
    let mut check = ip_cleanup::Check::begin(&cfg_snapshot.azure_target);
    let swap_res = match &mut check {
        Ok(task) => azure::swap_public_ip(&cfg_snapshot, task, force_even_if_stopped, move |lvl, msg| {
            push_log(&inner_log, lvl, msg);
            emit_state_changed(&app_log);
        }),
        Err(e) => Err(e.clone()),
    };

    let active_pip = swap_res.as_ref().ok().map(|outcome| outcome.new_pip_name.clone());
    let ts_full = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let ts_short = Local::now().format("%H:%M:%S").to_string();
    let mut subscription_ip = None;

    let final_res = match swap_res {
        Ok(outcome) => {
            push_log(inner, "INFO", &outcome.message);

            // Persist updated target metadata (new pip_name & last_known_ip) & reset scheduled rotation anchor
            let mut updated_cfg = cfg_snapshot.clone();
            updated_cfg.azure_target = outcome.updated_target.clone();
            updated_cfg.last_rotate_epoch = Utc::now().timestamp();
            let _ = config::save_config(&updated_cfg);

            // Sync Clash Verge (primary node + optional same-IP sibling nodes)
            let mut clash_synced = false;
            let mut sync_detail = String::new();
            let can_sync_clash = updated_cfg.clash.enabled
                && (!updated_cfg.clash.node_name.trim().is_empty()
                    || (updated_cfg.clash.sync_same_ip_nodes
                        && clash::is_valid_public_ipv4(&outcome.old_ip)));
            if can_sync_clash {
                push_log(
                    inner,
                    "INFO",
                    &format!(
                        "正在同步 Clash 节点 {} -> {} 并触发热重载...",
                        if updated_cfg.clash.node_name.trim().is_empty() {
                            format!("(同 IP {})", outcome.old_ip)
                        } else {
                            updated_cfg.clash.node_name.clone()
                        },
                        outcome.new_ip
                    ),
                );
                let sync_res = clash::sync_clash_ip_with_old(
                    &updated_cfg.clash,
                    &outcome.new_ip,
                    Some(&outcome.old_ip),
                );
                clash_synced = sync_res.ok;
                sync_detail = sync_res.message.clone();
                push_log(inner, if sync_res.ok { "INFO" } else { "WARN" }, &sync_res.message);
                if let Ok(mut g) = inner.lock() {
                    g.last_sync = Some(sync_res);
                }
            } else if updated_cfg.clash.enabled {
                sync_detail = "未绑定 Clash 节点，已跳过同步".into();
                push_log(inner, "WARN", "未匹配到 Clash 目标节点，已跳过 Clash 同步，请在「Clash」页确认");
            }

            // Wait briefly for Azure dataplane + Clash reload propagation, then verify Google 204
            let mut verify_latency_ms = None;
            if updated_cfg.clash.enabled && clash_synced {
                push_log(inner, "INFO", "等待 3 秒后复测新 IP 的 Google 204 连通性...");
                thread::sleep(Duration::from_secs(3));
                let probe = clash::probe_google_connectivity(&updated_cfg, false);
                verify_latency_ms = probe.latency_ms;
                push_log(
                    inner,
                    if probe.ok { "INFO" } else { "WARN" },
                    &format!("新 IP 复测结果: {}", probe.message),
                );
                if let Ok(mut g) = inner.lock() {
                    g.last_probe = Some(probe);
                }
            }

            let refreshed_clash = clash::inspect_clash_status_for_vm(
                &updated_cfg.clash,
                &updated_cfg.azure_target.last_known_ip,
            );

            let history_item = SwapHistoryItem {
                timestamp: ts_full.clone(),
                trigger: trigger.to_string(),
                old_ip: outcome.old_ip.clone(),
                new_ip: outcome.new_ip.clone(),
                old_pip_name: outcome.old_pip_name.clone(),
                new_pip_name: outcome.new_pip_name.clone(),
                old_pip_deleted: outcome.old_pip_deleted,
                clash_synced,
                verify_latency_ms,
                success: true,
                message: if sync_detail.is_empty() {
                    outcome.message.clone()
                } else {
                    format!("{}；{}", outcome.message, sync_detail)
                },
            };
            config::append_history(history_item);

            if let Ok(mut g) = inner.lock() {
                sync_today_counter(&mut g);
                g.config = updated_cfg;
                g.clash = refreshed_clash;
                g.swaps_today += 1;
                g.total_swaps += 1;
                g.consecutive_swap_failures = 0;
                g.last_swap_time = ts_short.clone();
                g.last_check_time = ts_short;
                g.last_check_result = format!("已换IP {}", outcome.new_ip);
                if g.config.watchdog_interval_min > 0 {
                    g.watchdog_state = "cooldown".into();
                    g.cooldown_until =
                        Some(Instant::now() + Duration::from_secs(g.config.cooldown_min as u64 * 60));
                } else {
                    g.watchdog_state = "off".into();
                    g.cooldown_until = None;
                }
            }

            subscription_ip = Some(outcome.new_ip.clone());
            Ok(if clash_synced {
                format!("更换成功：{} -> {}，Clash 已热重载", outcome.old_ip, outcome.new_ip)
            } else {
                outcome.message
            })
        }
        Err(e) => {
            push_log(inner, "ERROR", &format!("更换 IP 失败: {}", e));
            let history_item = SwapHistoryItem {
                timestamp: ts_full,
                trigger: trigger.to_string(),
                old_ip: cfg_snapshot.azure_target.last_known_ip.clone(),
                new_ip: String::new(),
                old_pip_name: cfg_snapshot.azure_target.pip_name.clone(),
                new_pip_name: String::new(),
                old_pip_deleted: false,
                clash_synced: false,
                verify_latency_ms: None,
                success: false,
                message: e.clone(),
            };
            config::append_history(history_item);

            if let Ok(mut g) = inner.lock() {
                g.consecutive_swap_failures += 1;
                g.last_check_time = ts_short;
                g.last_check_result = "换IP失败".into();
                if g.config.watchdog_interval_min == 0 {
                    g.watchdog_state = "off".into();
                } else if g.consecutive_swap_failures >= 2 {
                    g.watchdog_state = "tripped".into();
                    g.next_check_at = None;
                    g.cooldown_until = None;
                } else {
                    g.watchdog_state = "cooldown".into();
                    g.cooldown_until = Some(Instant::now() + Duration::from_secs(120));
                }
            }
            Err(e)
        }
    };

    // Always reconcile, even when Azure CLI failed after mutating a resource.
    if let Ok(task) = check {
        task.finish(&cfg_snapshot.azure_direct_proxy, active_pip.as_deref(), |lvl, message| {
            push_log(inner, lvl, message);
        });
    }
    swapping_flag.store(false, Ordering::SeqCst);
    emit_state_changed(app);
    if let Some(ip) = subscription_ip {
        subscription::push_after_swap(app.clone(), ip);
    }
    final_res
}

// ========================== Tauri Commands ==========================

#[tauri::command]
async fn get_dashboard(refresh_azure: Option<bool>, state: State<'_, AppState>) -> Result<DashboardSnapshot, String> {
    let inner = state.inner.clone();
    let do_refresh = refresh_azure.unwrap_or(false);
    let swapping = state.swapping.clone();
    let installing_az = state.installing_az.clone();
    let refreshing_billing = state.refreshing_billing.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let cfg = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.clone()
        };

        let clash_info =
            clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);

        if do_refresh {
            let cli = azure::detect_azure_cli(&cfg.azure_direct_proxy);
            let acc = if cli.installed {
                azure::get_account(&cfg.azure_direct_proxy)
            } else {
                AzureAccountInfo::default()
            };
            if let Ok(mut g) = inner.lock() {
                g.az_cli = cli;
                g.az_account = acc;
                g.clash = clash_info;
                if matches!(
                    g.watchdog_state.as_str(),
                    "unconfigured" | "unconfigured_clash" | "running"
                ) {
                    g.watchdog_state =
                        compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
                }
            }
        } else if let Ok(mut g) = inner.lock() {
            g.clash = clash_info;
            if matches!(
                g.watchdog_state.as_str(),
                "unconfigured" | "unconfigured_clash" | "running"
            ) {
                g.watchdog_state =
                    compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
            }
        }

        let g = inner.lock().map_err(|_| "状态锁异常")?;
        let history_count = config::load_history().len();
        Ok(DashboardSnapshot {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            config: g.config.clone(),
            az_cli: g.az_cli.clone(),
            az_account: g.az_account.clone(),
            clash: g.clash.clone(),
            billing: g.billing.clone(),
            last_probe: g.last_probe.clone(),
            last_sync: g.last_sync.clone(),
            watchdog: build_watchdog_status(&g),
            autostart: config::is_autostart_enabled(),
            swapping: swapping.load(Ordering::SeqCst),
            installing_az: installing_az.load(Ordering::SeqCst),
            refreshing_billing: refreshing_billing.load(Ordering::SeqCst),
            install_progress: g.install_progress.clone(),
            last_swap_time: g.last_swap_time.clone(),
            history_count,
        })
    })
    .await
    .map_err(|e| format!("任务异常: {}", e))?
}

#[tauri::command]
async fn run_probe(app: AppHandle, state: State<'_, AppState>) -> Result<ProbeResult, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.clone()
        };
        let res = clash::probe_google_connectivity(&cfg, true);
        push_log(
            &inner,
            if res.ok { "INFO" } else { "WARN" },
            &format!("手动连通性检测: {}", res.message),
        );
        if let Ok(mut g) = inner.lock() {
            g.last_probe = Some(res.clone());
            g.last_check_time = res.checked_at.clone();
            g.last_check_result = if res.ok {
                format!("正常 {}ms", res.latency_ms.unwrap_or(0))
            } else if res.baseline_ok == Some(false) {
                "直连离线".into()
            } else {
                "连通异常".into()
            };
        }
        emit_state_changed(&app);
        Ok(res)
    })
    .await
    .map_err(|e| format!("探测任务异常: {}", e))?
}

#[tauri::command]
async fn manual_swap_ip(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let inner = state.inner.clone();
    let swapping = state.swapping.clone();
    tauri::async_runtime::spawn_blocking(move || {
        push_log(&inner, "INFO", "用户触发手动更换 Azure 公网 IP");
        execute_full_swap(&app, &inner, &swapping, "manual", true)
    })
    .await
    .map_err(|e| format!("换 IP 任务异常: {}", e))?
}

#[tauri::command]
async fn manual_sync_clash(
    ip_override: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ClashSyncResult, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (clash_cfg, target_ip, old_ip_hint, vm_ip) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            let ip = ip_override
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    if !g.config.azure_target.last_known_ip.is_empty() {
                        Some(g.config.azure_target.last_known_ip.clone())
                    } else if !g.clash.node_current_ip.is_empty() {
                        Some(g.clash.node_current_ip.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            let old_hint = if !g.clash.node_current_ip.is_empty() {
                Some(g.clash.node_current_ip.clone())
            } else {
                None
            };
            (
                g.config.clash.clone(),
                ip,
                old_hint,
                g.config.azure_target.last_known_ip.clone(),
            )
        };
        if target_ip.is_empty() {
            return Err("当前没有可同步的 IP，请先刷新 Azure 目标或填写 IP".into());
        }
        let res = clash::sync_clash_ip_with_old(&clash_cfg, &target_ip, old_ip_hint.as_deref());
        push_log(&inner, if res.ok { "INFO" } else { "WARN" }, &res.message);
        let refreshed = clash::inspect_clash_status_for_vm(&clash_cfg, &vm_ip);
        if let Ok(mut g) = inner.lock() {
            g.last_sync = Some(res.clone());
            g.clash = refreshed;
        }
        emit_state_changed(&app);
        Ok(res)
    })
    .await
    .map_err(|e| format!("同步任务异常: {}", e))?
}

#[tauri::command]
fn set_watchdog_interval(
    minutes: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchdogStatus, String> {
    let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
    g.config.watchdog_interval_min = minutes;
    let _ = config::save_config(&g.config);
    g.consecutive_swap_failures = 0;
    g.cooldown_until = None;
    if minutes == 0 {
        g.watchdog_state = "off".into();
        g.next_check_at = None;
    } else {
        g.watchdog_state = compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
        g.next_check_at = Some(Instant::now() + Duration::from_secs(minutes as u64 * 60));
    }
    let wd = build_watchdog_status(&g);
    drop(g);
    push_log(
        &state.inner,
        "INFO",
        &if minutes == 0 {
            "已关闭自动更换守护".into()
        } else {
            format!("自动更换守护已设为每 {} 分钟检测 Google 204", minutes)
        },
    );
    emit_state_changed(&app);
    Ok(wd)
}

#[tauri::command]
fn set_auto_rotate_hours(
    hours: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchdogStatus, String> {
    let valid_hours = match hours {
        0 | 4 | 12 | 24 | 72 | 168 => hours,
        _ => 0,
    };
    let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
    g.config.auto_rotate_hours = valid_hours;
    if valid_hours > 0 && g.config.last_rotate_epoch <= 0 {
        g.config.last_rotate_epoch = Utc::now().timestamp();
    }
    let _ = config::save_config(&g.config);
    let wd = build_watchdog_status(&g);
    drop(g);

    let msg = if valid_hours == 0 {
        "已关闭定时轮换 IP".to_string()
    } else if valid_hours >= 24 {
        format!("定时轮换 IP 已设为每 {} 天自动更换（无论通不通）", valid_hours / 24)
    } else {
        format!("定时轮换 IP 已设为每 {} 小时自动更换（无论通不通）", valid_hours)
    };
    push_log(&state.inner, "INFO", &msg);
    emit_state_changed(&app);
    Ok(wd)
}

#[tauri::command]
fn reset_watchdog_circuit(app: AppHandle, state: State<'_, AppState>) -> Result<WatchdogStatus, String> {
    let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
    g.consecutive_swap_failures = 0;
    g.cooldown_until = None;
    g.watchdog_state = compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
    if g.config.watchdog_interval_min > 0 {
        g.next_check_at = Some(Instant::now() + Duration::from_secs(15));
    }
    let wd = build_watchdog_status(&g);
    drop(g);
    push_log(&state.inner, "INFO", "已解除看门狗熔断并恢复巡检");
    emit_state_changed(&app);
    Ok(wd)
}

// -------- Azure CLI Module Commands --------

#[tauri::command]
async fn install_az_cli(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    if state
        .installing_az
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Azure CLI 正在安装中，请稍候".into());
    }

    let inner = state.inner.clone();
    let flag = state.installing_az.clone();
    let app_clone = app.clone();

    let res = tauri::async_runtime::spawn_blocking(move || {
        let proxy = ensure_direct_proxy_ready(&app_clone, &inner);
        let inner_p = inner.clone();
        let app_p = app_clone.clone();
        let out = azure::install_azure_cli(&proxy, move |msg| {
            push_log(&inner_p, "INFO", msg);
            if let Ok(mut g) = inner_p.lock() {
                g.install_progress = msg.to_string();
            }
            emit_state_changed(&app_p);
        });

        let cli = azure::detect_azure_cli(&proxy);
        if let Ok(mut g) = inner.lock() {
            g.az_cli = cli;
            g.install_progress.clear();
        }
        flag.store(false, Ordering::SeqCst);
        emit_state_changed(&app_clone);
        out
    })
    .await
    .map_err(|e| format!("安装线程异常: {}", e))?;

    if let Err(ref e) = res {
        push_log(&state.inner, "ERROR", &format!("Azure CLI 安装失败: {}", e));
    } else if let Ok(ref m) = res {
        push_log(&state.inner, "INFO", m);
    }
    res
}

#[tauri::command]
async fn az_login_browser(
    tenant: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AzureAccountInfo, String> {
    let inner = state.inner.clone();
    let active_pid = state.active_login_pid.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let eff_tenant = {
            let mut g = inner.lock().map_err(|_| "状态锁异常")?;
            if let Some(ref t) = tenant {
                g.config.azure_tenant = t.trim().to_string();
                let _ = config::save_config(&g.config);
            }
            g.config.azure_tenant.clone()
        };
        let proxy = ensure_direct_proxy_ready(&app, &inner);
        push_log(
            &inner,
            "INFO",
            &if eff_tenant.is_empty() {
                "正在拉起真实浏览器执行 az login（已禁用 WAM 自动绑死账号）...".into()
            } else {
                format!("正在拉起真实浏览器执行 az login --tenant {} ...", eff_tenant)
            },
        );
        let inner_mfa = inner.clone();
        let app_mfa = app.clone();
        let acc = match azure::login_browser(&proxy, &eff_tenant, &active_pid, move |mfa_tid| {
            push_log(
                &inner_mfa,
                "WARN",
                &format!(
                    "检测到租户 {} 要求 MFA 双重验证（AADSTS50076），已自动填入租户 ID 并重新拉起浏览器验证...",
                    mfa_tid
                ),
            );
            if let Ok(mut g) = inner_mfa.lock() {
                g.config.azure_tenant = mfa_tid.to_string();
                let _ = config::save_config(&g.config);
            }
            let _ = app_mfa.emit("az-mfa-tenant", mfa_tid);
            emit_state_changed(&app_mfa);
        }) {
            Ok(a) => a,
            Err(e) => {
                push_log(&inner, "ERROR", &format!("浏览器登录失败: {}", e));
                emit_state_changed(&app);
                return Err(e);
            }
        };
        push_log(
            &inner,
            "INFO",
            &format!("Azure 授权成功：{}（订阅：{}）", acc.user_name, acc.subscription_name),
        );
        if let Ok(mut g) = inner.lock() {
            g.az_account = acc.clone();
            if g.config.azure_target.subscription_id.is_empty() {
                g.config.azure_target.subscription_id = acc.subscription_id.clone();
                g.config.azure_target.subscription_name = acc.subscription_name.clone();
                let _ = config::save_config(&g.config);
            }
            if g.watchdog_state == "unconfigured" || g.watchdog_state == "unconfigured_clash" {
                g.watchdog_state =
                    compute_idle_watchdog_state(&g.config, true, &g.clash);
            }
        }
        emit_state_changed(&app);
        Ok(acc)
    })
    .await
    .map_err(|e| format!("登录任务异常: {}", e))?
}

#[tauri::command]
async fn az_login_device_code(
    tenant: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AzureAccountInfo, String> {
    let inner = state.inner.clone();
    let active_pid = state.active_login_pid.clone();
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let eff_tenant = {
            let mut g = inner.lock().map_err(|_| "状态锁异常")?;
            if let Some(ref t) = tenant {
                g.config.azure_tenant = t.trim().to_string();
                let _ = config::save_config(&g.config);
            }
            g.config.azure_tenant.clone()
        };
        let proxy = ensure_direct_proxy_ready(&app_clone, &inner);
        push_log(&inner, "INFO", "正在获取 Azure 设备码登录凭据...");
        let inner_cb = inner.clone();
        let app_cb = app_clone.clone();
        let inner_mfa = inner.clone();
        let app_mfa = app_clone.clone();
        let acc = match azure::login_device_code(
            &proxy,
            &eff_tenant,
            &active_pid,
            move |notice| {
                push_log(
                    &inner_cb,
                    "INFO",
                    &format!("设备码: {} — 请访问 {}", notice.code, notice.url),
                );
                let _ = app_cb.emit("az-device-code", &notice);
            },
            move |mfa_tid| {
                push_log(
                    &inner_mfa,
                    "WARN",
                    &format!(
                        "检测到租户 {} 要求 MFA 双重验证（AADSTS50076），已自动填入租户 ID 并重新获取设备码...",
                        mfa_tid
                    ),
                );
                if let Ok(mut g) = inner_mfa.lock() {
                    g.config.azure_tenant = mfa_tid.to_string();
                    let _ = config::save_config(&g.config);
                }
                let _ = app_mfa.emit("az-mfa-tenant", mfa_tid);
                emit_state_changed(&app_mfa);
            },
        ) {
            Ok(a) => a,
            Err(e) => {
                push_log(&inner, "ERROR", &format!("设备码登录失败: {}", e));
                emit_state_changed(&app_clone);
                return Err(e);
            }
        };
        push_log(
            &inner,
            "INFO",
            &format!("设备码授权成功：{}（订阅：{}）", acc.user_name, acc.subscription_name),
        );
        if let Ok(mut g) = inner.lock() {
            g.az_account = acc.clone();
            if g.config.azure_target.subscription_id.is_empty() {
                g.config.azure_target.subscription_id = acc.subscription_id.clone();
                g.config.azure_target.subscription_name = acc.subscription_name.clone();
                let _ = config::save_config(&g.config);
            }
            if g.watchdog_state == "unconfigured" || g.watchdog_state == "unconfigured_clash" {
                g.watchdog_state =
                    compute_idle_watchdog_state(&g.config, true, &g.clash);
            }
        }
        emit_state_changed(&app_clone);
        Ok(acc)
    })
    .await
    .map_err(|e| format!("设备码登录异常: {}", e))?
}

#[tauri::command]
fn az_cancel_login(state: State<'_, AppState>) -> Result<String, String> {
    if azure::cancel_active_login(&state.active_login_pid) {
        push_log(&state.inner, "WARN", "用户取消了正在进行的 Azure 登录");
        Ok("已取消登录".into())
    } else {
        Ok("当前没有进行中的登录任务".into())
    }
}

#[tauri::command]
async fn az_logout(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let proxy = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.azure_direct_proxy.clone()
        };
        let msg = azure::logout(&proxy)?;
        if let Ok(mut g) = inner.lock() {
            g.az_account = AzureAccountInfo::default();
            if g.watchdog_state == "running" || g.watchdog_state == "unconfigured_clash" {
                g.watchdog_state = "unconfigured".into();
            }
        }
        push_log(&inner, "INFO", &msg);
        emit_state_changed(&app);
        Ok(msg)
    })
    .await
    .map_err(|e| format!("退出登录异常: {}", e))?
}

#[tauri::command]
async fn list_az_subscriptions(state: State<'_, AppState>) -> Result<Vec<AzureSubscriptionItem>, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let proxy = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.azure_direct_proxy.clone()
        };
        azure::list_subscriptions(&proxy)
    })
    .await
    .map_err(|e| format!("拉取订阅异常: {}", e))?
}

#[tauri::command]
async fn select_az_subscription(
    subscription_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AzureAccountInfo, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let proxy = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.azure_direct_proxy.clone()
        };
        let acc = azure::set_subscription(&subscription_id, &proxy)?;
        if let Ok(mut g) = inner.lock() {
            g.az_account = acc.clone();
            g.config.azure_target.subscription_id = acc.subscription_id.clone();
            g.config.azure_target.subscription_name = acc.subscription_name.clone();
            let _ = config::save_config(&g.config);
        }
        push_log(&inner, "INFO", &format!("已切换 Azure 订阅: {}", acc.subscription_name));
        emit_state_changed(&app);
        Ok(acc)
    })
    .await
    .map_err(|e| format!("切换订阅异常: {}", e))?
}

#[tauri::command]
async fn list_az_vms(state: State<'_, AppState>) -> Result<Vec<AzureVmItem>, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let proxy = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.azure_direct_proxy.clone()
        };
        azure::list_vms(&proxy)
    })
    .await
    .map_err(|e| format!("拉取 VM 列表异常: {}", e))?
}

#[tauri::command]
async fn select_az_vm(
    resource_group: String,
    vm_name: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<VmNetworkInfo, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (proxy, saved, acc) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.azure_direct_proxy.clone(),
                g.config.azure_target.clone(),
                g.az_account.clone(),
            )
        };
        let net = azure::inspect_vm_network(&resource_group, &vm_name, &saved, &proxy)?;
        if let Ok(mut g) = inner.lock() {
            let mut t = AzureTargetConfig {
                subscription_id: acc.subscription_id.clone(),
                subscription_name: acc.subscription_name.clone(),
                resource_group: net.resource_group.clone(),
                vm_name: net.vm_name.clone(),
                nic_name: net.nic_name.clone(),
                ip_config_name: net.ip_config_name.clone(),
                pip_name: net.pip_name.clone(),
                pip_prefix: if !net.pip_name.is_empty() {
                    net.pip_name.clone()
                } else {
                    format!("{}-ip", net.vm_name)
                },
                location: net.location.clone(),
                sku_name: net.sku_name.clone(),
                sku_tier: net.sku_tier.clone(),
                zones: net.zones.clone(),
                last_known_ip: net.current_ip.clone(),
            };
            if t.pip_prefix.is_empty() {
                t.pip_prefix = format!("{}-ip", t.vm_name);
            }
            g.config.azure_target = t;
            let _ = config::save_config(&g.config);
        }
        push_log(
            &inner,
            "INFO",
            &format!(
                "已绑定目标 VM: {}/{} (当前 IP: {} · SKU: {} · 网卡: {})",
                net.resource_group, net.vm_name, net.current_ip, net.sku_name, net.nic_name
            ),
        );

        // Automatically match Clash node by VM public IP (never blindly guess an unrelated node)
        if !net.current_ip.trim().is_empty() {
            let clash_cfg_snap = inner.lock().ok().map(|g| g.config.clash.clone());
            if let Some(ccfg) = clash_cfg_snap {
                let m = clash::match_node_by_vm_ip(&ccfg, &net.current_ip);
                if m.matched {
                    let mut updated_ccfg = ccfg.clone();
                    updated_ccfg.node_name = m.node_name.clone();
                    let refreshed =
                        clash::inspect_clash_status_for_vm(&updated_ccfg, &net.current_ip);
                    if let Ok(mut g) = inner.lock() {
                        g.config.clash.node_name = m.node_name.clone();
                        let _ = config::save_config(&g.config);
                        g.clash = refreshed;
                        if matches!(
                            g.watchdog_state.as_str(),
                            "unconfigured" | "unconfigured_clash" | "running"
                        ) {
                            g.watchdog_state = compute_idle_watchdog_state(
                                &g.config,
                                g.az_account.logged_in,
                                &g.clash,
                            );
                        }
                    }
                    push_log(&inner, "INFO", &m.message);
                    let _ = ensure_node_probe_proxy_if_needed(&app, &inner, false);
                } else {
                    let refreshed = clash::inspect_clash_status_for_vm(&ccfg, &net.current_ip);
                    if let Ok(mut g) = inner.lock() {
                        g.clash = refreshed;
                        if matches!(
                            g.watchdog_state.as_str(),
                            "unconfigured" | "unconfigured_clash" | "running"
                        ) {
                            g.watchdog_state = compute_idle_watchdog_state(
                                &g.config,
                                g.az_account.logged_in,
                                &g.clash,
                            );
                        }
                    }
                    push_log(&inner, "WARN", &m.message);
                }
            }
        }
        emit_state_changed(&app);
        Ok(net)
    })
    .await
    .map_err(|e| format!("读取 VM 网络异常: {}", e))?
}

#[tauri::command]
async fn refresh_target_ip(app: AppHandle, state: State<'_, AppState>) -> Result<VmNetworkInfo, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (proxy, target) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (g.config.azure_direct_proxy.clone(), g.config.azure_target.clone())
        };
        if !target.is_configured() {
            return Err("尚未绑定 Azure 目标 VM".into());
        }
        let net = azure::inspect_vm_network(&target.resource_group, &target.vm_name, &target, &proxy)?;
        if let Ok(mut g) = inner.lock() {
            g.config.azure_target.nic_name = net.nic_name.clone();
            g.config.azure_target.ip_config_name = net.ip_config_name.clone();
            g.config.azure_target.pip_name = net.pip_name.clone();
            g.config.azure_target.last_known_ip = net.current_ip.clone();
            g.config.azure_target.location = net.location.clone();
            g.config.azure_target.sku_name = net.sku_name.clone();
            g.config.azure_target.sku_tier = net.sku_tier.clone();
            g.config.azure_target.zones = net.zones.clone();
            let _ = config::save_config(&g.config);
        }
        push_log(
            &inner,
            "INFO",
            &format!("已刷新 Azure 实时 IP: {} ({})", net.current_ip, net.power_state),
        );
        emit_state_changed(&app);
        Ok(net)
    })
    .await
    .map_err(|e| format!("刷新 IP 异常: {}", e))?
}

#[tauri::command]
async fn list_orphan_pips(state: State<'_, AppState>) -> Result<Vec<OrphanPipItem>, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (proxy, rg) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.azure_direct_proxy.clone(),
                g.config.azure_target.resource_group.clone(),
            )
        };
        azure::list_orphan_pips(&rg, &proxy)
    })
    .await
    .map_err(|e| format!("查询未绑定 IP 异常: {}", e))?
}

#[tauri::command]
async fn cleanup_orphan_pip(
    resource_group: String,
    pip_name: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _ip_guard = ip_cleanup::IP_OPERATIONS.try_lock().map_err(|_| "公网 IP 正在变更或检查中")?;
        let proxy = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.azure_direct_proxy.clone()
        };
        azure::delete_pip(&resource_group, &pip_name, &proxy)?;
        push_log(&inner, "INFO", &format!("已清理闲置公网 IP: {}", pip_name));
        Ok(format!("已删除闲置公网 IP: {}", pip_name))
    })
    .await
    .map_err(|e| format!("清理 IP 异常: {}", e))?
}

// Manual and scheduled refreshes must use the same live Azure inventory.
// Posted IP-hours alone cannot tell us whether a resource still exists.
fn sync_billing(
    inner: &Arc<Mutex<SharedState>>,
    cfg: &AppConfig,
    logged_in: bool,
    sub_fallback: &str,
    previous: &BillingSnapshot,
) -> BillingSnapshot {
    let mut snap = azure::fetch_billing_and_traffic(cfg, logged_in, sub_fallback, Some(previous));
    if !snap.subscription_id.is_empty() && ip_cleanup::needs_check(snap.public_ips) {
        let mut target = cfg.azure_target.clone();
        if target.subscription_id.is_empty() {
            target.subscription_id.clone_from(&snap.subscription_id);
        }
        if target.is_configured() && target.subscription_id.eq_ignore_ascii_case(&snap.subscription_id) {
            check_billing_ips(inner, &target, &cfg.azure_direct_proxy, &cfg.billing, &mut snap);
        }
    }
    config::save_billing_cache(&snap);
    if let Ok(mut g) = inner.lock() {
        g.billing = snap.clone();
    }
    snap
}

fn check_billing_ips(
    inner: &Arc<Mutex<SharedState>>,
    target: &AzureTargetConfig,
    proxy: &str,
    cfg: &BillingConfig,
    snap: &mut BillingSnapshot,
) {
    // Persist a check even when the swap holds the lock. The retry thread
    // acquires the same lock before it can touch this VM's resources.
    let guard = ip_cleanup::IP_OPERATIONS.try_lock();
    let task = match ip_cleanup::Check::for_billing(target) {
        Ok(task) => task,
        Err(e) => {
            push_log(inner, "WARN", &format!("账单刷新时无法登记公网 IP 检查: {e}"));
            return;
        }
    };
    let Some(ips) = snap.public_ips else {
        push_log(inner, "WARN", "账单刷新时无法获取公网 IP 列表，已安排空闲复查");
        return;
    };
    let Ok(_guard) = guard else {
        push_log(inner, "INFO", "账单刷新时公网 IP 正在变更，已安排空闲复查");
        return;
    };
    push_log(inner, "INFO", &format!(
        "账单刷新检测到静态公网 IPv4 共 {} 个、未绑定 {} 个，复查目标 VM 的闲置地址",
        ips.allocated, ips.unbound
    ));
    let verified = task.finish(proxy, None, |level, msg| push_log(inner, level, msg));
    if verified && ips.unbound > 0 {
        refresh_ip_projection(snap, cfg, proxy, inner);
    }
}

fn refresh_ip_projection(
    snap: &mut BillingSnapshot,
    billing: &BillingConfig,
    proxy: &str,
    inner: &Arc<Mutex<SharedState>>,
) {
    let Some(ips) = azure::fetch_public_ip_inventory(&snap.subscription_id, proxy) else {
        push_log(inner, "WARN", "复查后未能重新读取公网 IP 数量，保留上次查询结果");
        return;
    };
    let cycle = config::BillingCycle::new(Utc::now().date_naive(), billing.traffic_billing_day);
    if snap.cycle_start == Some(cycle.start) {
        azure::update_ip_forecast(snap, ips, cycle);
        config::recompute_billing_pace_at(snap, billing, cycle.today);
    }
}

#[tauri::command]
async fn refresh_billing(app: AppHandle, state: State<'_, AppState>) -> Result<BillingSnapshot, String> {
    if state
        .refreshing_billing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在刷新流量与费用，请稍候".into());
    }
    emit_state_changed(&app);
    let inner = state.inner.clone();
    let flag = state.refreshing_billing.clone();
    let app_clone = app.clone();

    let res = tauri::async_runtime::spawn_blocking(move || {
        let (cfg, logged_in, sub_fallback, prev_billing) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.clone(),
                g.az_account.logged_in,
                g.az_account.subscription_id.clone(),
                g.billing.clone(),
            )
        };
        let snap = sync_billing(&inner, &cfg, logged_in, &sub_fallback, &prev_billing);
        push_log(
            &inner,
            "INFO",
            &format!(
                "刷新用量与账单完成：流量 {} / {}G，本月 {}，余额 {}，状态：{}",
                snap.traffic_used_gb
                    .map(|v| format!("{:.1}G", v))
                    .unwrap_or_else(|| "--".into()),
                snap.traffic_free_gb,
                snap.month_cost
                    .map(|v| format!("{}{:.1}", snap.currency_symbol, v))
                    .unwrap_or_else(|| "--".into()),
                snap.balance
                    .map(|v| format!("{}{:.1}", snap.currency_symbol, v))
                    .unwrap_or_else(|| "--".into()),
                snap.status_note
            ),
        );
        flag.store(false, Ordering::SeqCst);
        emit_state_changed(&app_clone);
        Ok(snap)
    })
    .await
    .map_err(|e| format!("刷新用量任务异常: {}", e))?;

    res
}

#[tauri::command]
fn set_billing_refresh_interval(
    hours: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    let valid_hours = match hours {
        1 | 4 | 12 | 24 | 72 => hours,
        _ => 4,
    };
    {
        let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
        g.config.billing.refresh_interval_hours = valid_hours;
        config::save_config(&g.config)?;
    }
    let label = if valid_hours >= 24 {
        format!("{}D", valid_hours / 24)
    } else {
        format!("{}H", valid_hours)
    };
    push_log(&state.inner, "INFO", &format!("费用与流量自动更新周期已设为 {}", label));
    emit_state_changed(&app);
    build_snapshot(&state)
}

// -------- Settings / Misc Commands --------

#[tauri::command]
fn save_settings(
    azure_direct_proxy: String,
    azure_tenant: String,
    probe_mode: String,
    probe_url: String,
    probe_proxy_url: String,
    probe_timeout_ms: u64,
    baseline_check_enabled: bool,
    baseline_url: String,
    swap_strategy: String,
    retry_if_same_ip: bool,
    retry_count: u32,
    retry_delay_sec: u64,
    cooldown_min: u32,
    max_swaps_per_day: u32,
    clash: ClashSyncConfig,
    billing: BillingConfig,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    {
        let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
        g.config.azure_direct_proxy = azure_direct_proxy.trim().to_string();
        g.config.azure_tenant = azure_tenant.trim().to_string();
        g.config.probe_mode = if probe_mode == "proxy_port" {
            "proxy_port".into()
        } else {
            "clash_node".into()
        };
        g.config.probe_url = if probe_url.trim().is_empty() {
            "http://www.gstatic.com/generate_204".into()
        } else {
            probe_url.trim().to_string()
        };
        g.config.probe_proxy_url = probe_proxy_url.trim().to_string();
        g.config.probe_timeout_ms = probe_timeout_ms.clamp(1500, 20000);
        g.config.baseline_check_enabled = baseline_check_enabled;
        g.config.baseline_url = if baseline_url.trim().is_empty() {
            "http://connect.rom.miui.com/generate_204".into()
        } else {
            baseline_url.trim().to_string()
        };
        g.config.swap_strategy = if swap_strategy == "create_first" {
            "create_first".into()
        } else {
            "delete_first".into()
        };
        g.config.retry_if_same_ip = retry_if_same_ip;
        g.config.retry_count = retry_count.clamp(1, 5);
        g.config.retry_delay_sec = retry_delay_sec.clamp(3, 60);
        g.config.cooldown_min = cooldown_min.clamp(1, 60);
        g.config.max_swaps_per_day = max_swaps_per_day.clamp(1, 30);
        g.config.clash = clash;
        g.config.billing = BillingConfig {
            free_traffic_gb: billing.free_traffic_gb.clamp(1.0, 100000.0),
            fixed_monthly_cost_usd: billing.fixed_monthly_cost_usd.max(0.0),
            refresh_interval_hours: match billing.refresh_interval_hours {
                1 | 4 | 12 | 24 | 72 => billing.refresh_interval_hours,
                _ => 4,
            },
            manual_balance: billing.manual_balance.filter(|v| v.is_finite()),
            expiry_date: billing.expiry_date.trim().to_string(),
            traffic_billing_day: billing.traffic_billing_day.clamp(1, 28),
        };
        config::save_config(&g.config)?;
        g.clash = clash::inspect_clash_status_for_vm(
            &g.config.clash,
            &g.config.azure_target.last_known_ip,
        );
        if matches!(
            g.watchdog_state.as_str(),
            "unconfigured" | "unconfigured_clash" | "running"
        ) {
            g.watchdog_state =
                compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
        }
        let bcfg = g.config.billing.clone();
        let loc = g.config.azure_target.location.clone();
        config::apply_billing_config_defaults(&mut g.billing, &bcfg, &loc);
        config::save_billing_cache(&g.billing);
    }
    // Keep managed `azureip-guard-probe` listener target in sync if user switched Clash node
    let _ = ensure_node_probe_proxy_if_needed(&app, &state.inner, false);
    push_log(&state.inner, "INFO", "已保存配置");
    emit_state_changed(&app);
    build_snapshot(&state)
}

#[tauri::command]
async fn test_proxy_port(state: State<'_, AppState>) -> Result<ProbeResult, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut cfg = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.clone()
        };
        cfg.probe_mode = "proxy_port".into();
        let res = clash::probe_google_connectivity(&cfg, false);
        push_log(
            &inner,
            if res.ok { "INFO" } else { "WARN" },
            &format!("代理端口测通 ({}): {}", cfg.probe_proxy_url, res.message),
        );
        Ok(res)
    })
    .await
    .map_err(|e| format!("代理端口检测异常: {}", e))?
}

#[tauri::command]
async fn test_direct_proxy(state: State<'_, AppState>) -> Result<String, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.clone()
        };
        let (ok, _ms, msg) = clash::probe_baseline(&cfg);
        if ok {
            Ok(msg)
        } else {
            Err(msg)
        }
    })
    .await
    .map_err(|e| format!("直连检测异常: {}", e))?
}

#[tauri::command]
async fn ensure_clash_direct_port(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DirectPortOutcome, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let clash_cfg = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            g.config.clash.clone()
        };
        let out = clash::ensure_direct_listener(&clash_cfg)?;
        let vm_ip = inner
            .lock()
            .map(|g| g.config.azure_target.last_known_ip.clone())
            .unwrap_or_default();
        let refreshed = clash::inspect_clash_status_for_vm(&clash_cfg, &vm_ip);
        if let Ok(mut g) = inner.lock() {
            g.config.azure_direct_proxy = out.proxy_url.clone();
            let _ = config::save_config(&g.config);
            g.clash = refreshed;
        }
        push_log(&inner, "INFO", &out.message);
        emit_state_changed(&app);
        Ok(out)
    })
    .await
    .map_err(|e| format!("注入直连端口异常: {}", e))?
}

#[tauri::command]
async fn ensure_clash_node_probe_port(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DirectPortOutcome, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (clash_cfg, vm_ip) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.clash.clone(),
                g.config.azure_target.last_known_ip.clone(),
            )
        };
        let out = clash::ensure_node_probe_listener(&clash_cfg)?;
        let refreshed = clash::inspect_clash_status_for_vm(&clash_cfg, &vm_ip);
        if let Ok(mut g) = inner.lock() {
            g.config.probe_proxy_url = out.proxy_url.clone();
            let _ = config::save_config(&g.config);
            g.clash = refreshed;
            if matches!(
                g.watchdog_state.as_str(),
                "unconfigured" | "unconfigured_clash" | "running"
            ) {
                g.watchdog_state =
                    compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
            }
        }
        push_log(&inner, "INFO", &out.message);
        emit_state_changed(&app);
        Ok(out)
    })
    .await
    .map_err(|e| format!("注入节点专用判定端口异常: {}", e))?
}

#[tauri::command]
async fn match_clash_node_by_vm_ip(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<NodeMatchOutcome, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (clash_cfg, vm_ip) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.clash.clone(),
                g.config.azure_target.last_known_ip.clone(),
            )
        };
        let res = clash::match_node_by_vm_ip(&clash_cfg, &vm_ip);
        if res.matched {
            let mut updated_ccfg = clash_cfg.clone();
            updated_ccfg.node_name = res.node_name.clone();
            let refreshed = clash::inspect_clash_status_for_vm(&updated_ccfg, &vm_ip);
            if let Ok(mut g) = inner.lock() {
                g.config.clash.node_name = res.node_name.clone();
                let _ = config::save_config(&g.config);
                g.clash = refreshed;
                if matches!(
                    g.watchdog_state.as_str(),
                    "unconfigured" | "unconfigured_clash" | "running"
                ) {
                    g.watchdog_state =
                        compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
                }
            }
            push_log(&inner, "INFO", &res.message);
            let _ = ensure_node_probe_proxy_if_needed(&app, &inner, false);
        } else {
            let refreshed = clash::inspect_clash_status_for_vm(&clash_cfg, &vm_ip);
            if let Ok(mut g) = inner.lock() {
                g.clash = refreshed;
            }
            push_log(&inner, "WARN", &res.message);
        }
        emit_state_changed(&app);
        Ok(res)
    })
    .await
    .map_err(|e| format!("匹配 Clash 节点异常: {}", e))?
}

#[tauri::command]
fn toggle_autostart(enabled: bool, state: State<'_, AppState>) -> Result<String, String> {
    config::set_autostart(enabled)?;
    let msg = if enabled {
        "已开启开机静默自启（托盘后台运行）"
    } else {
        "已取消开机自启"
    };
    push_log(&state.inner, "INFO", msg);
    Ok(msg.into())
}

#[tauri::command]
fn create_desktop_shortcut(state: State<'_, AppState>) -> Result<String, String> {
    let msg = config::create_desktop_shortcut()?;
    push_log(&state.inner, "INFO", &msg);
    Ok(msg)
}

#[tauri::command]
fn open_dir(kind: String, state: State<'_, AppState>) -> Result<(), String> {
    let target = if kind == "clash" {
        let g = state.inner.lock().map_err(|_| "状态锁异常")?;
        std::path::PathBuf::from(&g.config.clash.verge_dir)
    } else {
        config::app_data_dir()
    };
    config::open_directory(&target)
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    config::open_external_url(&url)
}

#[tauri::command]
fn get_logs(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let g = state.inner.lock().map_err(|_| "状态锁异常")?;
    Ok(g.logs.iter().cloned().collect())
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) -> Result<(), String> {
    let mut g = state.inner.lock().map_err(|_| "状态锁异常")?;
    g.logs.clear();
    Ok(())
}

#[tauri::command]
async fn check_guard_updates(state: State<'_, AppState>) -> Result<UpdateCheckResult, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (proxy_port, direct_proxy) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.probe_proxy_url.clone(),
                g.config.azure_direct_proxy.clone(),
            )
        };
        let res = updater::check_guard_updates(&proxy_port, &direct_proxy)?;
        push_log(&inner, "INFO", &format!("检查 Guard 更新: {}", res.message));
        Ok(res)
    })
    .await
    .map_err(|e| format!("检查更新任务异常: {}", e))?
}

#[tauri::command]
async fn check_az_cli_updates(state: State<'_, AppState>) -> Result<UpdateCheckResult, String> {
    let inner = state.inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (proxy_port, direct_proxy, installed, version) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.probe_proxy_url.clone(),
                g.config.azure_direct_proxy.clone(),
                g.az_cli.installed,
                g.az_cli.version.clone(),
            )
        };
        let res = updater::check_az_cli_updates(installed, &version, &proxy_port, &direct_proxy)?;
        push_log(&inner, "INFO", &format!("检查 Azure CLI 更新: {}", res.message));
        Ok(res)
    })
    .await
    .map_err(|e| format!("检查 Azure CLI 更新任务异常: {}", e))?
}

#[tauri::command]
async fn run_guard_update(
    download_url: String,
    sha256_url: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let inner = state.inner.clone();
    let allow_exit = state.allow_exit.clone();
    let msg = tauri::async_runtime::spawn_blocking(move || {
        let (proxy_port, direct_proxy) = {
            let g = inner.lock().map_err(|_| "状态锁异常")?;
            (
                g.config.probe_proxy_url.clone(),
                g.config.azure_direct_proxy.clone(),
            )
        };
        push_log(&inner, "INFO", "开始下载并校验 AzureIP Guard 新版本...");
        let m = updater::download_and_prepare_guard_update(
            &download_url,
            &sha256_url,
            &proxy_port,
            &direct_proxy,
        )?;
        push_log(&inner, "INFO", &m);
        Ok::<String, String>(m)
    })
    .await
    .map_err(|e| format!("更新任务异常: {}", e))??;

    // Allow clean exit after returning message to WebView so the detached updater swaps & relaunches
    let app_clone = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        allow_exit.store(true, Ordering::SeqCst);
        app_clone.exit(0);
    });

    Ok(msg)
}

#[tauri::command]
fn get_history() -> Result<Vec<SwapHistoryItem>, String> {
    Ok(config::load_history())
}

#[tauri::command]
fn clear_history(state: State<'_, AppState>) -> Result<(), String> {
    config::clear_history()?;
    push_log(&state.inner, "INFO", "已清空更换历史记录");
    Ok(())
}

// ========================== Background Watchdog ==========================

fn spawn_ip_cleanup_retries(
    app: AppHandle,
    inner: Arc<Mutex<SharedState>>,
    swapping: Arc<AtomicBool>,
) {
    // Independent of the watchdog interval, cooldown and daily swap limit.
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(60));
        for path in ip_cleanup::pending_files() {
            if swapping.load(Ordering::SeqCst) {
                break;
            }
            let Ok(_guard) = ip_cleanup::IP_OPERATIONS.try_lock() else {
                break;
            };
            // A swap may have completed between reading the directory and acquiring the lock.
            if !path.is_file() {
                continue;
            }
            let proxy = match inner.lock() {
                Ok(g) if g.az_account.logged_in
                    && !matches!(g.watchdog_state.as_str(), "probing" | "retrying" | "swapping") =>
                {
                    g.config.azure_direct_proxy.clone()
                }
                _ => break,
            };
            let proxy = if proxy.is_empty() || clash::is_proxy_reachable(&proxy) {
                proxy
            } else {
                String::new()
            };
            match ip_cleanup::load(&path) {
                Ok(check) => {
                    let verified = check.finish(&proxy, None, |level, msg| push_log(&inner, level, msg));
                    if verified {
                        let (mut snap, cfg) = match inner.lock() {
                            Ok(g) if g.billing.subscription_id.eq_ignore_ascii_case(check.subscription()) =>
                                (g.billing.clone(), g.config.billing.clone()),
                            _ => continue,
                        };
                        refresh_ip_projection(&mut snap, &cfg, &proxy, &inner);
                        if let Ok(mut g) = inner.lock() {
                            if g.billing.updated_epoch == snap.updated_epoch
                                && g.billing.subscription_id == snap.subscription_id
                            {
                                g.billing = snap;
                                config::save_billing_cache(&g.billing);
                            }
                        }
                        emit_state_changed(&app);
                    }
                }
                Err(e) => push_log(&inner, "WARN", &format!("读取公网 IP 待检查任务失败: {e}")),
            }
        }
    });
}

fn spawn_watchdog_thread(
    app: AppHandle,
    inner: Arc<Mutex<SharedState>>,
    swapping: Arc<AtomicBool>,
) {
    let mut next_schedule_retry_at: Option<Instant> = None;

    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(1));

        // 1. Check unconditional scheduled IP rotation (4H / 12H / 1D / 3D / 7D)
        let mut cap_warn_msg: Option<String> = None;
        let scheduled_due_cfg: Option<AppConfig> = {
            let mut g = match inner.lock() {
                Ok(g) => g,
                Err(_) => continue,
            };
            sync_today_counter(&mut g);
            let retry_ok = next_schedule_retry_at
                .map(|t| Instant::now() >= t)
                .unwrap_or(true);
            if retry_ok
                && !swapping.load(Ordering::SeqCst)
                && g.config.auto_rotate_hours > 0
                && g.config.azure_target.is_configured()
                && g.az_account.logged_in
            {
                let interval_secs = (g.config.auto_rotate_hours as i64) * 3600;
                let now_epoch = Utc::now().timestamp();
                if g.config.last_rotate_epoch <= 0 {
                    g.config.last_rotate_epoch = now_epoch;
                    let _ = config::save_config(&g.config);
                    None
                } else if now_epoch - g.config.last_rotate_epoch >= interval_secs {
                    if g.swaps_today >= g.config.max_swaps_per_day {
                        cap_warn_msg = Some(format!(
                            "定时轮换 IP 到点，但今日已达换 IP 上限（{} 次），顺延至明日或调整上限",
                            g.config.max_swaps_per_day
                        ));
                        next_schedule_retry_at = Some(Instant::now() + Duration::from_secs(30 * 60));
                        None
                    } else {
                        Some(g.config.clone())
                    }
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(msg) = cap_warn_msg {
            push_log(&inner, "WARN", &msg);
        }

        if let Some(scfg) = scheduled_due_cfg {
            // Check domestic direct baseline before calling Azure API to avoid failing while campus network is offline
            if scfg.baseline_check_enabled {
                let (base_ok, _ms, base_msg) = clash::probe_baseline(&scfg);
                if !base_ok {
                    push_log(
                        &inner,
                        "WARN",
                        &format!("定时轮换 IP 到点但直连基线不可达（{}），5 分钟后重试", base_msg),
                    );
                    next_schedule_retry_at = Some(Instant::now() + Duration::from_secs(5 * 60));
                    continue;
                }
            }
            push_log(
                &inner,
                "INFO",
                &format!(
                    "触发定时自动换 IP（周期 {}H，无论当前通不通），开始执行...",
                    scfg.auto_rotate_hours
                ),
            );
            next_schedule_retry_at = None;
            let res = execute_full_swap(&app, &inner, &swapping, "schedule", false);
            if res.is_err() {
                // Avoid hammering Azure API every second on transient error; retry in 10 min
                next_schedule_retry_at = Some(Instant::now() + Duration::from_secs(10 * 60));
            }
            continue;
        }

        // 2. Check fault-triggered connectivity watchdog
        let should_check = {
            let mut g = match inner.lock() {
                Ok(g) => g,
                Err(_) => continue,
            };
            sync_today_counter(&mut g);

            if swapping.load(Ordering::SeqCst)
                || g.config.watchdog_interval_min == 0
                || g.watchdog_state == "tripped"
                || !g.config.azure_target.is_configured()
                || !g.az_account.logged_in
                || !is_watchdog_probe_ready(&g.config, &g.clash)
            {
                if g.config.watchdog_interval_min > 0
                    && matches!(
                        g.watchdog_state.as_str(),
                        "running" | "unconfigured" | "unconfigured_clash"
                    )
                {
                    g.watchdog_state =
                        compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
                }
                false
            } else if let Some(cd) = g.cooldown_until {
                if Instant::now() >= cd {
                    g.cooldown_until = None;
                    g.watchdog_state = "running".into();
                    g.next_check_at = Some(
                        Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                    );
                }
                false
            } else if let Some(next) = g.next_check_at {
                Instant::now() >= next
            } else {
                g.next_check_at = Some(
                    Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                );
                false
            }
        };

        if !should_check {
            continue;
        }

        let cfg = {
            match inner.lock() {
                Ok(mut g) => {
                    g.watchdog_state = "probing".into();
                    g.config.clone()
                }
                Err(_) => continue,
            }
        };
        emit_state_changed(&app);

        let res1 = clash::probe_google_connectivity(&cfg, true);
        if res1.ok {
            if let Ok(mut g) = inner.lock() {
                g.last_probe = Some(res1.clone());
                g.last_check_time = res1.checked_at;
                g.last_check_result = format!("正常 {}ms", res1.latency_ms.unwrap_or(0));
                g.watchdog_state = "running".into();
                g.consecutive_swap_failures = 0;
                g.next_check_at = Some(
                    Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                );
            }
            emit_state_changed(&app);
            continue;
        }

        // If direct baseline is offline, DO NOT swap IP!
        if res1.baseline_ok == Some(false) {
            push_log(&inner, "WARN", &format!("看门狗检测到直连基线异常，跳过换 IP: {}", res1.message));
            if let Ok(mut g) = inner.lock() {
                g.last_probe = Some(res1.clone());
                g.last_check_time = res1.checked_at;
                g.last_check_result = "直连离线".into();
                g.watchdog_state = "campus_offline".into();
                g.next_check_at = Some(
                    Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                );
            }
            emit_state_changed(&app);
            continue;
        }

        // Debounce retries before swapping
        push_log(
            &inner,
            "WARN",
            &format!(
                "看门狗首次 Google 204 探测失败（{}），开始 {} 次复检（间隔 {}s）",
                res1.message, cfg.retry_count, cfg.retry_delay_sec
            ),
        );
        if let Ok(mut g) = inner.lock() {
            g.last_probe = Some(res1.clone());
            g.last_check_time = res1.checked_at;
            g.last_check_result = "复检中".into();
            g.watchdog_state = "retrying".into();
        }
        emit_state_changed(&app);

        let mut recovered = false;
        let mut campus_down = false;
        for attempt in 1..=cfg.retry_count.max(1) {
            thread::sleep(Duration::from_secs(cfg.retry_delay_sec.max(3)));
            let still_enabled = inner
                .lock()
                .map(|g| g.config.watchdog_interval_min > 0 && !swapping.load(Ordering::SeqCst))
                .unwrap_or(false);
            if !still_enabled {
                recovered = true;
                break;
            }
            let r = clash::probe_google_connectivity(&cfg, true);
            if let Ok(mut g) = inner.lock() {
                g.last_probe = Some(r.clone());
                g.last_check_time = r.checked_at.clone();
            }
            if r.ok {
                push_log(&inner, "INFO", &format!("第 {} 次复检已恢复正常（{}），取消换 IP", attempt, r.message));
                recovered = true;
                if let Ok(mut g) = inner.lock() {
                    g.last_check_result = format!("正常 {}ms", r.latency_ms.unwrap_or(0));
                    g.watchdog_state = "running".into();
                    g.next_check_at = Some(
                        Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                    );
                }
                emit_state_changed(&app);
                break;
            }
            if r.baseline_ok == Some(false) {
                campus_down = true;
                push_log(&inner, "WARN", "复检期间直连基线不可达，取消换 IP");
                if let Ok(mut g) = inner.lock() {
                    g.last_check_result = "直连离线".into();
                    g.watchdog_state = "campus_offline".into();
                    g.next_check_at = Some(
                        Instant::now() + Duration::from_secs(g.config.watchdog_interval_min as u64 * 60),
                    );
                }
                emit_state_changed(&app);
                break;
            }
            push_log(&inner, "WARN", &format!("第 {} 次复检仍失败: {}", attempt, r.message));
        }

        if recovered || campus_down {
            continue;
        }

        // Check daily quota cap before triggering swap
        let over_limit = {
            let mut g = match inner.lock() {
                Ok(g) => g,
                Err(_) => continue,
            };
            sync_today_counter(&mut g);
            if g.swaps_today >= g.config.max_swaps_per_day {
                g.watchdog_state = "tripped".into();
                g.last_check_result = "达每日上限·熔断".into();
                g.next_check_at = None;
                true
            } else {
                false
            }
        };

        if over_limit {
            push_log(
                &inner,
                "ERROR",
                &format!(
                    "今日自动换 IP 已达上限（{} 次），看门狗已熔断保护，请人工确认后解除",
                    cfg.max_swaps_per_day
                ),
            );
            emit_state_changed(&app);
            continue;
        }

        push_log(&inner, "WARN", "连续复检均无法连通 Google 204（直连正常），开始自动更换 Azure IP...");
        let _ = execute_full_swap(&app, &inner, &swapping, "watchdog", false);
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut cfg = config::load_config();
    let start_background = std::env::args().any(|a| a.eq_ignore_ascii_case("--background"));
    let mut clash_init =
        clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
    // Only auto-select a Clash node on startup when it matches the bound VM's exact public IP.
    // Never guess an unrelated node (e.g. first airport proxy) when no IP match exists.
    if cfg.clash.node_name.trim().is_empty() && !cfg.azure_target.last_known_ip.trim().is_empty() {
        let m = clash::match_node_by_vm_ip(&cfg.clash, &cfg.azure_target.last_known_ip);
        if m.matched {
            cfg.clash.node_name = m.node_name;
            let _ = config::save_config(&cfg);
            clash_init =
                clash::inspect_clash_status_for_vm(&cfg.clash, &cfg.azure_target.last_known_ip);
        }
    }
    let billing_init = config::load_billing_cache(&cfg.billing, &cfg.azure_target.location);
    let history_init = config::load_history();
    let today = Local::now().format("%Y-%m-%d").to_string();
    let swaps_today = history_init
        .iter()
        .filter(|h| h.success && h.timestamp.starts_with(&today))
        .count() as u32;
    let total_swaps = history_init.iter().filter(|h| h.success).count() as u32;
    let last_swap_time = history_init
        .iter()
        .find(|h| h.success)
        .map(|h| h.timestamp.clone())
        .unwrap_or_default();

    let initial_wd_state = if cfg.watchdog_interval_min == 0 {
        "off".to_string()
    } else {
        "unconfigured".to_string()
    };
    let initial_next = if cfg.watchdog_interval_min == 0 {
        None
    } else {
        Some(Instant::now() + Duration::from_secs(cfg.watchdog_interval_min as u64 * 60))
    };

    let shared = Arc::new(Mutex::new(SharedState {
        config: cfg,
        az_cli: AzureCliInfo::default(),
        az_account: AzureAccountInfo::default(),
        clash: clash_init,
        billing: billing_init,
        last_probe: None,
        last_sync: None,
        watchdog_state: initial_wd_state,
        next_check_at: initial_next,
        cooldown_until: None,
        last_check_time: "--:--:--".into(),
        last_check_result: "等待检测".into(),
        swaps_today_date: today,
        swaps_today,
        total_swaps,
        consecutive_swap_failures: 0,
        last_swap_time,
        install_progress: String::new(),
        logs: config::load_recent_runtime_logs(MAX_LOGS).into_iter().collect(),
    }));
    push_log(&shared, "INFO", "AzureIP Guard 已启动");

    let allow_exit = Arc::new(AtomicBool::new(false));
    let swapping = Arc::new(AtomicBool::new(false));
    let installing_az = Arc::new(AtomicBool::new(false));
    let refreshing_billing = Arc::new(AtomicBool::new(false));
    let active_login_pid = Arc::new(Mutex::new(None));

    let allow_exit_run = allow_exit.clone();
    let allow_exit_tray = allow_exit.clone();
    let shared_setup = shared.clone();
    let shared_tray = shared.clone();
    let swapping_setup = swapping.clone();
    let swapping_tray = swapping.clone();
    let billing_flag_boot = refreshing_billing.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            open_or_focus_main_window(app);
        }))
        .manage(subscription::SubscriptionStore::default())
        .manage(AppState {
            inner: shared,
            allow_exit,
            swapping,
            installing_az,
            refreshing_billing,
            active_login_pid,
        })
        .invoke_handler(tauri::generate_handler![
            get_dashboard,
            run_probe,
            manual_swap_ip,
            manual_sync_clash,
            subscription::manage_subscriptions,
            set_watchdog_interval,
            set_auto_rotate_hours,
            reset_watchdog_circuit,
            install_az_cli,
            az_login_browser,
            az_login_device_code,
            az_cancel_login,
            az_logout,
            list_az_subscriptions,
            select_az_subscription,
            list_az_vms,
            select_az_vm,
            refresh_target_ip,
            list_orphan_pips,
            cleanup_orphan_pip,
            refresh_billing,
            set_billing_refresh_interval,
            save_settings,
            test_proxy_port,
            test_direct_proxy,
            ensure_clash_direct_port,
            ensure_clash_node_probe_port,
            match_clash_node_by_vm_ip,
            toggle_autostart,
            create_desktop_shortcut,
            open_dir,
            open_external_url,
            get_logs,
            clear_logs,
            check_guard_updates,
            check_az_cli_updates,
            run_guard_update,
            get_history,
            clear_history,
        ])
        .setup(move |app| {
            let show_i = MenuItem::with_id(app, "show", "打开 AzureIP Guard", true, None::<&str>)?;
            let probe_i = MenuItem::with_id(app, "probe", "立即检测 Google 204", true, None::<&str>)?;
            let swap_i = MenuItem::with_id(app, "swap", "手动更换 Azure IP", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出 AzureIP Guard", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &probe_i, &swap_i, &quit_i])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .show_menu_on_left_click(false)
                .tooltip("AzureIP Guard")
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" => open_or_focus_main_window(app),
                    "probe" => {
                        let inner_c = shared_tray.clone();
                        let app_c = app.clone();
                        thread::spawn(move || {
                            if let Ok(cfg) = inner_c.lock().map(|g| g.config.clone()) {
                                let res = clash::probe_google_connectivity(&cfg, true);
                                push_log(
                                    &inner_c,
                                    if res.ok { "INFO" } else { "WARN" },
                                    &format!("托盘检测: {}", res.message),
                                );
                                if let Ok(mut g) = inner_c.lock() {
                                    g.last_probe = Some(res.clone());
                                    g.last_check_time = res.checked_at;
                                    g.last_check_result = if res.ok {
                                        format!("正常 {}ms", res.latency_ms.unwrap_or(0))
                                    } else {
                                        "连通异常".into()
                                    };
                                }
                                emit_state_changed(&app_c);
                            }
                        });
                    }
                    "swap" => {
                        let inner_c = shared_tray.clone();
                        let swap_c = swapping_tray.clone();
                        let app_c = app.clone();
                        thread::spawn(move || {
                            push_log(&inner_c, "INFO", "从托盘菜单触发手动更换 IP");
                            let _ = execute_full_swap(&app_c, &inner_c, &swap_c, "manual", true);
                        });
                    }
                    "quit" => {
                        allow_exit_tray.store(true, Ordering::SeqCst);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        open_or_focus_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _tray = tray_builder.build(app)?;

            if start_background {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.close();
                }
            }

            // Initial async direct-port check/injection + Azure CLI + account + billing/traffic probe on startup
            let inner_boot = shared_setup.clone();
            let app_boot = app.handle().clone();
            thread::spawn(move || {
                let proxy = ensure_direct_proxy_ready(&app_boot, &inner_boot);
                let _ = ensure_node_probe_proxy_if_needed(&app_boot, &inner_boot, false);
                let cli = azure::detect_azure_cli(&proxy);
                let acc = if cli.installed {
                    azure::get_account(&proxy)
                } else {
                    AzureAccountInfo::default()
                };
                if let Ok(mut g) = inner_boot.lock() {
                    g.az_cli = cli;
                    g.az_account = acc;
                    if matches!(
                        g.watchdog_state.as_str(),
                        "unconfigured" | "unconfigured_clash" | "running"
                    ) {
                        g.watchdog_state =
                            compute_idle_watchdog_state(&g.config, g.az_account.logged_in, &g.clash);
                    }
                }
                emit_state_changed(&app_boot);

                // Periodic traffic & billing sync honoring configurable refresh_interval_hours (1H/4H/12H/1D/3D)
                loop {
                    let (cfg_snap, logged_in, sub_fb, last_epoch, prev_billing) = match inner_boot.lock() {
                        Ok(g) => (
                            g.config.clone(),
                            g.az_account.logged_in,
                            g.az_account.subscription_id.clone(),
                            g.billing.updated_epoch,
                            g.billing.clone(),
                        ),
                        Err(_) => break,
                    };
                    let interval_secs = (cfg_snap.billing.refresh_interval_hours.max(1) as i64) * 3600;
                    let now = Utc::now();
                    let cycle = config::BillingCycle::new(now.date_naive(), cfg_snap.billing.traffic_billing_day);
                    let due = cycle.needs_refresh(&prev_billing)
                        || last_epoch <= 0
                        || now.timestamp() - last_epoch >= interval_secs;

                    if logged_in
                        && due
                        && billing_flag_boot
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                    {
                        emit_state_changed(&app_boot);
                        let b = sync_billing(&inner_boot, &cfg_snap, logged_in, &sub_fb, &prev_billing);
                        push_log(
                            &inner_boot,
                            "INFO",
                            &format!(
                                "自动刷新用量与账单完成：流量 {} / {}G，本月 {}，余额 {}",
                                b.traffic_used_gb
                                    .map(|v| format!("{:.1}G", v))
                                    .unwrap_or_else(|| "--".into()),
                                b.traffic_free_gb,
                                b.month_cost
                                    .map(|v| format!("{}{:.1}", b.currency_symbol, v))
                                    .unwrap_or_else(|| "--".into()),
                                b.balance
                                    .map(|v| format!("{}{:.1}", b.currency_symbol, v))
                                    .unwrap_or_else(|| "--".into()),
                            ),
                        );
                        billing_flag_boot.store(false, Ordering::SeqCst);
                        emit_state_changed(&app_boot);
                    }
                    thread::sleep(Duration::from_secs(10 * 60));
                }
            });

            spawn_ip_cleanup_retries(app.handle().clone(), shared_setup.clone(), swapping_setup.clone());
            spawn_watchdog_thread(app.handle().clone(), shared_setup, swapping_setup);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building AzureIP Guard");

    app.run(move |_app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !allow_exit_run.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
    });
}
