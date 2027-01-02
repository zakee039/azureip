import "./style.css";
import appIcon from "./assets/icon.png";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { bindSubscriptions, refreshSubscriptions, renderSubscriptions } from "./subscriptions";

interface AzureTargetConfig {
  subscription_id: string;
  subscription_name: string;
  resource_group: string;
  vm_name: string;
  nic_name: string;
  ip_config_name: string;
  pip_name: string;
  pip_prefix: string;
  location: string;
  sku_name: string;
  sku_tier: string;
  zones: string[];
  last_known_ip: string;
}

interface ClashSyncConfig {
  enabled: boolean;
  verge_dir: string;
  node_name: string;
  sync_extra_profiles: boolean;
  sync_same_ip_nodes: boolean;
  reload_via_pipe: boolean;
  close_stale_connections: boolean;
  http_controller_url: string;
  http_controller_secret: string;
}

interface BillingConfig {
  free_traffic_gb: number;
  fixed_monthly_cost_usd: number;
  refresh_interval_hours: number;
  manual_balance: number | null;
  expiry_date: string;
  traffic_billing_day: number;
}

interface BillingSnapshot {
  subscription_id: string;
  traffic_used_gb: number | null;
  traffic_before_today_gb: number | null;
  traffic_today_gb: number | null;
  traffic_free_gb: number;
  traffic_free_source: string;
  traffic_source: string;
  month_cost: number | null;
  cost_before_today: number | null;
  cost_today: number | null;
  charges: { public_ip: number; bandwidth: number; other: number } | null;
  public_ips: { allocated: number; unbound: number } | null;
  fixed_cost: number;
  fixed_cost_source: string;
  cost_source: string;
  egress_unit_price: number;
  egress_unit_price_usd: number;
  egress_price_source: string;
  balance: number | null;
  balance_source: string;
  expiry_date: string;
  expiry_source: string;
  currency_symbol: string;
  raw_currency: string;
  exchange_rate: number;
  updated_at: string;
  updated_epoch: number;
  status_note: string;
  cycle_days: number;
  cost_through: string | null;
  traffic_through: string | null;
  cycle_elapsed_days: number;
  traffic_elapsed_days: number;
  remaining_days: number | null;
  projected_month_traffic_gb: number | null;
  budget_monthly_traffic_gb: number | null;
  projected_month_cost: number | null;
  cost_projection_mode: string;
  dynamic_monthly_budget: number | null;
  estimated_runway_days: number | null;
  estimated_exhaust_date: string;
  cost_level: string;
  cost_overspeed: boolean;
}

interface AppConfig {
  azure_direct_proxy: string;
  azure_tenant: string;
  probe_mode: string;
  probe_url: string;
  probe_proxy_url: string;
  probe_timeout_ms: number;
  baseline_check_enabled: boolean;
  baseline_url: string;
  swap_strategy: string;
  retry_if_same_ip: boolean;
  watchdog_interval_min: number;
  auto_rotate_hours: number;
  last_rotate_epoch: number;
  retry_count: number;
  retry_delay_sec: number;
  cooldown_min: number;
  max_swaps_per_day: number;
  azure_target: AzureTargetConfig;
  clash: ClashSyncConfig;
  billing: BillingConfig;
}

interface AzureCliInfo {
  installed: boolean;
  az_path: string;
  python_exe: string;
  version: string;
}

interface AzureAccountInfo {
  logged_in: boolean;
  user_name: string;
  user_type: string;
  subscription_id: string;
  subscription_name: string;
  tenant_id: string;
  state: string;
  error: string;
}

interface AzureSubscriptionItem {
  id: string;
  name: string;
  state: string;
  is_default: boolean;
}

interface AzureVmItem {
  name: string;
  resource_group: string;
  location: string;
  power_state: string;
  public_ips: string;
  vm_size: string;
}

interface OrphanPipItem {
  name: string;
  resource_group: string;
  ip_address: string;
  sku: string;
  location: string;
}

interface ClashProfileItem {
  uid: string;
  name: string;
  file: string;
  is_current: boolean;
  has_target_node: boolean;
  node_ip: string;
}

interface ClashNodeInfo {
  name: string;
  server: string;
}

interface ClashStatusInfo {
  verge_dir: string;
  verge_found: boolean;
  mihomo_running: boolean;
  pipe_name: string;
  mihomo_version: string;
  active_profile_name: string;
  active_profile_file: string;
  node_name: string;
  node_current_ip: string;
  matched_node_in_active: boolean;
  available_nodes: string[];
  available_node_details: ClashNodeInfo[];
  other_profile_ip_matches: string[];
  local_profiles: ClashProfileItem[];
  detected_direct_port: number | null;
  detected_mixed_port: number | null;
  detected_node_probe_port: number | null;
}

interface DirectPortOutcome {
  port: number;
  proxy_url: string;
  injected: boolean;
  reloaded: boolean;
  message: string;
}

interface NodeMatchOutcome {
  matched: boolean;
  node_name: string;
  matched_count: number;
  other_profiles: string[];
  message: string;
}

interface ProbeResult {
  ok: boolean;
  mode: string;
  target: string;
  latency_ms: number | null;
  status_code: number | null;
  baseline_ok: boolean | null;
  message: string;
  checked_at: string;
}

interface ClashSyncResult {
  ok: boolean;
  updated_files: string[];
  reloaded: boolean;
  closed_connections: boolean;
  message: string;
}

interface WatchdogStatus {
  interval_min: number;
  state: string;
  next_check_sec: number;
  last_check_time: string;
  last_check_result: string;
  swaps_today: number;
  max_swaps_per_day: number;
  total_swaps: number;
  consecutive_swap_failures: number;
  auto_rotate_hours: number;
  next_rotate_epoch: number;
}

interface SwapHistoryItem {
  timestamp: string;
  trigger: string;
  old_ip: string;
  new_ip: string;
  old_pip_name: string;
  new_pip_name: string;
  old_pip_deleted: boolean;
  clash_synced: boolean;
  verify_latency_ms: number | null;
  success: boolean;
  message: string;
}

interface DeviceCodeNotice {
  url: string;
  code: string;
  raw_message: string;
}

interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  can_auto_update: boolean;
  release_url: string;
  download_url: string;
  sha256_url: string;
  release_notes: string;
  message: string;
}

interface DashboardSnapshot {
  app_version: string;
  config: AppConfig;
  az_cli: AzureCliInfo;
  az_account: AzureAccountInfo;
  clash: ClashStatusInfo;
  billing: BillingSnapshot;
  last_probe: ProbeResult | null;
  last_sync: ClashSyncResult | null;
  watchdog: WatchdogStatus;
  autostart: boolean;
  swapping: boolean;
  installing_az: boolean;
  refreshing_billing: boolean;
  install_progress: string;
  last_swap_time: string;
  history_count: number;
}

type SettingsTab = "cli" | "net" | "watchdog" | "billing" | "clash" | "subs" | "history";

const ui = {
  view: "home" as "home" | "settings",
  tab: "cli" as SettingsTab,
  pendingScrollTarget: "" as string,
  snap: null as DashboardSnapshot | null,
  draft: null as AppConfig | null,
  busy: false,
  probing: false,
  syncingClash: false,
  loadingVms: false,
  loadingSubs: false,
  loadingOrphans: false,
  loggingIn: false,
  testingProxy: false,
  injectingProbe: false,
  proxyTestOk: null as boolean | null,
  proxyTestMsg: "",
  testingDirect: false,
  injectingDirect: false,
  directTestOk: null as boolean | null,
  directTestMsg: "",
  matchingNode: false,
  clashMatchOk: null as boolean | null,
  clashMatchMsg: "",
  refreshingAll: false,
  checkingGuardUpdate: false,
  guardUpdateResult: null as UpdateCheckResult | null,
  showGuardUpdateModal: false,
  updatingGuard: false,
  checkingAzUpdate: false,
  azUpdateResult: null as UpdateCheckResult | null,
  subscriptions: [] as AzureSubscriptionItem[],
  vms: [] as AzureVmItem[],
  orphans: [] as OrphanPipItem[],
  history: [] as SwapHistoryItem[],
  logs: [] as string[],
  showLogs: false,
  showSwapConfirm: false,
  deviceCode: null as DeviceCodeNotice | null,
  notice: "",
  noticeTimer: 0 as number,
  countdownSec: 0,
};

function esc(s: string): string {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function showNotice(msg: string) {
  ui.notice = msg;
  const el = document.getElementById("notice-el");
  if (el) {
    el.textContent = msg;
    el.classList.add("show");
  }
  const toast = document.getElementById("global-toast");
  if (toast) {
    toast.textContent = msg;
    toast.classList.add("show");
  }
  window.clearTimeout(ui.noticeTimer);
  ui.noticeTimer = window.setTimeout(() => {
    ui.notice = "";
    const cur = document.getElementById("notice-el");
    if (cur) cur.classList.remove("show");
    const curToast = document.getElementById("global-toast");
    if (curToast) curToast.classList.remove("show");
  }, 8000);
}

function fmtSec(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

async function copyText(text: string, label: string) {
  if (!text) {
    showNotice(`${label}为空`);
    return;
  }
  try {
    await navigator.clipboard.writeText(text);
    showNotice(`已复制${label}`);
  } catch {
    showNotice("复制失败");
  }
}

async function refreshDashboard(refreshAzure = false, syncDraft = false) {
  try {
    const snap = await invoke<DashboardSnapshot>("get_dashboard", {
      refreshAzure,
    });
    ui.snap = snap;
    ui.countdownSec = snap.watchdog.next_check_sec;
    if (syncDraft || !ui.draft || ui.view === "home") {
      ui.draft = JSON.parse(JSON.stringify(snap.config));
    }
    render();
  } catch (e) {
    showNotice(`读取状态失败: ${String(e)}`);
  }
}

async function refreshHistory() {
  try {
    ui.history = await invoke<SwapHistoryItem[]>("get_history");
  } catch {
    ui.history = [];
  }
}

function syncDraftFromDom() {
  if (!ui.draft) return;
  const val = (id: string) => (document.getElementById(id) as HTMLInputElement | HTMLSelectElement | null)?.value;
  const num = (id: string, fallback: number) => {
    const raw = val(id);
    if (raw === undefined) return fallback;
    const n = Number(raw);
    return Number.isFinite(n) ? n : fallback;
  };
  const chk = (id: string, fallback: boolean) => {
    const el = document.getElementById(id) as HTMLInputElement | null;
    return el ? el.checked : fallback;
  };

  if (ui.tab === "cli") {
    const t = val("inp-az-tenant");
    if (t !== undefined) ui.draft.azure_tenant = t.trim();
  } else if (ui.tab === "net") {
    const pp = val("inp-probe-proxy");
    if (pp !== undefined) ui.draft.probe_proxy_url = pp.trim();
    const pu = val("inp-probe-url");
    if (pu !== undefined) ui.draft.probe_url = pu.trim();
    ui.draft.probe_timeout_ms = num("inp-probe-timeout", ui.draft.probe_timeout_ms);
    const dp = val("inp-direct-proxy");
    if (dp !== undefined) ui.draft.azure_direct_proxy = dp.trim();
    ui.draft.baseline_check_enabled = chk("chk-baseline", ui.draft.baseline_check_enabled);
    const bu = val("inp-baseline-url");
    if (bu !== undefined) ui.draft.baseline_url = bu.trim();
    ui.draft.retry_count = num("inp-retry-count", ui.draft.retry_count);
    ui.draft.retry_delay_sec = num("inp-retry-delay", ui.draft.retry_delay_sec);
  } else if (ui.tab === "watchdog") {
    ui.draft.cooldown_min = num("inp-cooldown-min", ui.draft.cooldown_min);
    ui.draft.max_swaps_per_day = num("inp-max-swaps", ui.draft.max_swaps_per_day);
    ui.draft.retry_if_same_ip = chk("chk-retry-same-ip", ui.draft.retry_if_same_ip);
  } else if (ui.tab === "billing") {
    ui.draft.billing.free_traffic_gb = num("inp-free-gb", ui.draft.billing.free_traffic_gb);
    ui.draft.billing.fixed_monthly_cost_usd = num("inp-fixed-cost-usd", ui.draft.billing.fixed_monthly_cost_usd);
    ui.draft.billing.traffic_billing_day = num("inp-billing-day", ui.draft.billing.traffic_billing_day);
    const balRaw = val("inp-manual-balance");
    if (balRaw !== undefined) {
      const trimmed = balRaw.trim();
      if (trimmed === "") {
        ui.draft.billing.manual_balance = null;
      } else {
        const parsed = Number(trimmed);
        if (Number.isFinite(parsed)) ui.draft.billing.manual_balance = parsed;
      }
    }
    const exp = val("inp-expiry-date");
    if (exp !== undefined) ui.draft.billing.expiry_date = exp.trim();
  } else if (ui.tab === "clash") {
    ui.draft.clash.enabled = chk("chk-clash-enabled", ui.draft.clash.enabled);
    const vd = val("inp-verge-dir");
    if (vd !== undefined) ui.draft.clash.verge_dir = vd.trim();
    const nn = val("inp-clash-node");
    if (nn !== undefined) ui.draft.clash.node_name = nn.trim();
    ui.draft.clash.sync_extra_profiles = chk("chk-sync-extra", ui.draft.clash.sync_extra_profiles);
    ui.draft.clash.sync_same_ip_nodes = chk("chk-sync-same-ip", ui.draft.clash.sync_same_ip_nodes);
    ui.draft.clash.reload_via_pipe = chk("chk-reload-pipe", ui.draft.clash.reload_via_pipe);
    ui.draft.clash.close_stale_connections = chk("chk-close-conns", ui.draft.clash.close_stale_connections);
    const cu = val("inp-http-ctrl");
    if (cu !== undefined) ui.draft.clash.http_controller_url = cu.trim();
    const cs = val("inp-http-secret");
    if (cs !== undefined) ui.draft.clash.http_controller_secret = cs.trim();
  }
}

async function saveCurrentSettings(toastMsg = "设置已保存") {
  syncDraftFromDom();
  if (!ui.draft) return;
  ui.busy = true;
  render();
  try {
    const snap = await invoke<DashboardSnapshot>("save_settings", {
      azureDirectProxy: ui.draft.azure_direct_proxy,
      azureTenant: ui.draft.azure_tenant,
      probeMode: ui.draft.probe_mode,
      probeUrl: ui.draft.probe_url,
      probeProxyUrl: ui.draft.probe_proxy_url,
      probeTimeoutMs: ui.draft.probe_timeout_ms,
      baselineCheckEnabled: ui.draft.baseline_check_enabled,
      baselineUrl: ui.draft.baseline_url,
      swapStrategy: ui.draft.swap_strategy,
      retryIfSameIp: ui.draft.retry_if_same_ip,
      retryCount: ui.draft.retry_count,
      retryDelaySec: ui.draft.retry_delay_sec,
      cooldownMin: ui.draft.cooldown_min,
      maxSwapsPerDay: ui.draft.max_swaps_per_day,
      clash: ui.draft.clash,
      billing: ui.draft.billing,
    });
    ui.snap = snap;
    ui.draft = JSON.parse(JSON.stringify(snap.config));
    showNotice(toastMsg);
  } catch (e) {
    showNotice(`保存失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

// ========================== Actions ==========================

async function doProbe() {
  if (ui.probing) return;
  ui.probing = true;
  render();
  try {
    const res = await invoke<ProbeResult>("run_probe");
    showNotice(res.message);
    await refreshDashboard(false, false);
  } catch (e) {
    showNotice(`检测失败: ${String(e)}`);
  } finally {
    ui.probing = false;
    render();
  }
}

async function doManualSwap() {
  ui.showSwapConfirm = false;
  render();
  try {
    showNotice("正在执行先删后建更换 IP 并同步 Clash...");
    const msg = await invoke<string>("manual_swap_ip");
    showNotice(msg);
    await refreshDashboard(false, true);
    await refreshHistory();
  } catch (e) {
    showNotice(`更换失败: ${String(e)}`);
    await refreshDashboard(false, false);
  }
}

async function doSyncClash() {
  if (ui.syncingClash) return;
  ui.syncingClash = true;
  render();
  try {
    const res = await invoke<ClashSyncResult>("manual_sync_clash", { ipOverride: null });
    showNotice(res.message);
    await refreshDashboard(false, false);
  } catch (e) {
    showNotice(`同步失败: ${String(e)}`);
  } finally {
    ui.syncingClash = false;
    render();
  }
}

async function doSetWatchdog(minutes: number) {
  try {
    const wd = await invoke<WatchdogStatus>("set_watchdog_interval", { minutes });
    if (ui.snap) ui.snap.watchdog = wd;
    if (ui.draft) ui.draft.watchdog_interval_min = minutes;
    ui.countdownSec = wd.next_check_sec;
    showNotice(minutes === 0 ? "已关闭断网自动换 IP 守护" : `断网守护已设为每 ${minutes} 分钟检测`);
    render();
  } catch (e) {
    showNotice(`设置守护失败: ${String(e)}`);
  }
}

async function doSetAutoRotate(hours: number) {
  try {
    const wd = await invoke<WatchdogStatus>("set_auto_rotate_hours", { hours });
    if (ui.snap) {
      ui.snap.watchdog = wd;
      ui.snap.config.auto_rotate_hours = hours;
    }
    if (ui.draft) ui.draft.auto_rotate_hours = hours;
    const lbl = hours === 0 ? "已关闭定时轮换 IP" : hours >= 24 ? `定时轮换已设为每 ${hours / 24}D` : `定时轮换已设为每 ${hours}H`;
    showNotice(lbl);
    render();
  } catch (e) {
    showNotice(`设置定时轮换失败: ${String(e)}`);
  }
}

async function doResetCircuit() {
  try {
    const wd = await invoke<WatchdogStatus>("reset_watchdog_circuit");
    if (ui.snap) ui.snap.watchdog = wd;
    ui.countdownSec = wd.next_check_sec;
    showNotice("已解除熔断，恢复看门狗巡检");
    render();
  } catch (e) {
    showNotice(`解除失败: ${String(e)}`);
  }
}

async function doRefreshTargetIp() {
  if (ui.busy) return;
  ui.busy = true;
  render();
  try {
    const net = await invoke<{ current_ip: string; power_state: string }>("refresh_target_ip");
    showNotice(`Azure 实时 IP: ${net.current_ip || "未分配"} (${net.power_state})`);
    await refreshDashboard(false, true);
  } catch (e) {
    showNotice(`刷新 Azure IP 失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

async function doRefreshBilling() {
  if (ui.snap?.refreshing_billing) return;
  if (!ui.snap?.az_account.logged_in) {
    showNotice("请先登录 Azure 账号再刷新流量与费用");
    return;
  }
  if (ui.snap) {
    ui.snap.refreshing_billing = true;
    render();
  }
  try {
    showNotice("正在拉取 Azure 流量与费用...");
    const b = await invoke<BillingSnapshot>("refresh_billing");
    showNotice(b.status_note || "流量与费用已刷新");
    await refreshDashboard(false, false);
  } catch (e) {
    showNotice(`刷新费用失败: ${String(e)}`);
    await refreshDashboard(false, false);
  }
}

async function doSetBillingInterval(hours: number) {
  try {
    const snap = await invoke<DashboardSnapshot>("set_billing_refresh_interval", { hours });
    ui.snap = snap;
    if (ui.draft) ui.draft.billing.refresh_interval_hours = hours;
    const lbl = hours >= 24 ? `${hours / 24}D` : `${hours}H`;
    showNotice(`流量与费用自动更新周期已设为 ${lbl}`);
    render();
  } catch (e) {
    showNotice(`设置周期失败: ${String(e)}`);
  }
}

async function doCheckGuardUpdate(openModalIfAvailable = true) {
  if (ui.checkingGuardUpdate || ui.updatingGuard) return;
  ui.checkingGuardUpdate = true;
  render();
  try {
    const res = await invoke<UpdateCheckResult>("check_guard_updates");
    ui.guardUpdateResult = res;
    if (res.update_available && openModalIfAvailable) {
      ui.showGuardUpdateModal = true;
    }
    showNotice(res.message);
  } catch (e) {
    showNotice(`检查 Guard 更新失败: ${String(e)}`);
  } finally {
    ui.checkingGuardUpdate = false;
    render();
  }
}

async function doCheckAzUpdate() {
  if (ui.checkingAzUpdate) return;
  ui.checkingAzUpdate = true;
  render();
  try {
    const res = await invoke<UpdateCheckResult>("check_az_cli_updates");
    ui.azUpdateResult = res;
    showNotice(res.message);
  } catch (e) {
    showNotice(`检查 Azure CLI 更新失败: ${String(e)}`);
  } finally {
    ui.checkingAzUpdate = false;
    render();
  }
}

async function doCheckAllUpdates() {
  if (ui.checkingGuardUpdate || ui.checkingAzUpdate || ui.updatingGuard) return;
  ui.checkingGuardUpdate = true;
  ui.checkingAzUpdate = true;
  render();
  try {
    const [guardRes, azRes] = await Promise.allSettled([
      invoke<UpdateCheckResult>("check_guard_updates"),
      invoke<UpdateCheckResult>("check_az_cli_updates"),
    ]);

    const errs: string[] = [];
    let guardUpd: UpdateCheckResult | null = null;
    let azUpd: UpdateCheckResult | null = null;

    if (guardRes.status === "fulfilled") {
      guardUpd = guardRes.value;
      ui.guardUpdateResult = guardUpd;
      if (guardUpd.update_available) {
        ui.showGuardUpdateModal = true;
      }
    } else {
      errs.push("Guard 检查失败");
    }

    if (azRes.status === "fulfilled") {
      azUpd = azRes.value;
      ui.azUpdateResult = azUpd;
    } else {
      errs.push("Azure CLI 检查失败");
    }

    if (guardUpd?.update_available && azUpd?.update_available) {
      showNotice(`发现新版本：Guard v${guardUpd.latest_version} / Azure CLI v${azUpd.latest_version}`);
    } else if (guardUpd?.update_available) {
      showNotice(`发现 Guard 新版本 v${guardUpd.latest_version}`);
    } else if (azUpd?.update_available) {
      showNotice(`发现 Azure CLI 新版本 v${azUpd.latest_version}`);
    } else if (errs.length > 0) {
      showNotice(errs.join("，"));
    } else {
      showNotice("Guard 与 Azure CLI 均已是最新版本");
    }
  } finally {
    ui.checkingGuardUpdate = false;
    ui.checkingAzUpdate = false;
    render();
  }
}

async function doRunGuardUpdate() {
  const upd = ui.guardUpdateResult;
  if (!upd || !upd.download_url || ui.updatingGuard) return;
  ui.updatingGuard = true;
  render();
  try {
    const msg = await invoke<string>("run_guard_update", {
      downloadUrl: upd.download_url,
      sha256Url: upd.sha256_url || "",
    });
    showNotice(msg);
  } catch (e) {
    ui.updatingGuard = false;
    showNotice(`更新失败: ${String(e)}`);
    render();
  }
}

async function doRefreshAll() {
  if (ui.refreshingAll) return;
  ui.refreshingAll = true;
  render();
  try {
    await refreshDashboard(true, false);
    if (ui.snap?.az_account.logged_in) {
      await invoke<BillingSnapshot>("refresh_billing").catch(() => null);
      await refreshDashboard(false, false);
    }
    showNotice("已刷新 Azure CLI、授权、流量费用与 Clash 状态");
  } finally {
    ui.refreshingAll = false;
    render();
  }
}

async function doInstallAzCli() {
  try {
    showNotice("开始通过直连端口下载微软官方 Azure CLI 安装包...");
    const msg = await invoke<string>("install_az_cli");
    showNotice(msg);
    await refreshDashboard(true, false);
  } catch (e) {
    showNotice(`安装失败: ${String(e)}`);
    await refreshDashboard(false, false);
  }
}

async function doAzLoginBrowser() {
  if (ui.loggingIn) return;
  syncDraftFromDom();
  ui.loggingIn = true;
  render();
  try {
    showNotice("正在拉起真实浏览器进行 Azure 授权...");
    const acc = await invoke<AzureAccountInfo>("az_login_browser", {
      tenant: ui.draft?.azure_tenant ?? "",
    });
    showNotice(`授权成功：${acc.user_name}`);
    await refreshDashboard(true, true);
  } catch (e) {
    showNotice(`登录失败: ${String(e)}`);
    await refreshDashboard(false, false);
  } finally {
    ui.loggingIn = false;
    render();
  }
}

async function doAzLoginDeviceCode() {
  if (ui.loggingIn) return;
  syncDraftFromDom();
  ui.loggingIn = true;
  ui.deviceCode = null;
  render();
  try {
    showNotice("正在获取设备码...");
    const acc = await invoke<AzureAccountInfo>("az_login_device_code", {
      tenant: ui.draft?.azure_tenant ?? "",
    });
    ui.deviceCode = null;
    showNotice(`设备码授权成功：${acc.user_name}`);
    await refreshDashboard(true, true);
  } catch (e) {
    ui.deviceCode = null;
    showNotice(`设备码登录失败: ${String(e)}`);
    await refreshDashboard(false, false);
  } finally {
    ui.loggingIn = false;
    render();
  }
}

async function doCancelAzLogin() {
  try {
    await invoke("az_cancel_login");
  } catch {
    // ignore
  }
  ui.deviceCode = null;
  ui.loggingIn = false;
  showNotice("已取消登录");
  render();
}

async function doAzLogout() {
  if (ui.busy) return;
  ui.busy = true;
  render();
  try {
    const msg = await invoke<string>("az_logout");
    ui.subscriptions = [];
    ui.vms = [];
    showNotice(msg);
    await refreshDashboard(true, false);
  } catch (e) {
    showNotice(`退出失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

async function doLoadSubscriptions() {
  if (ui.loadingSubs) return;
  ui.loadingSubs = true;
  render();
  try {
    ui.subscriptions = await invoke<AzureSubscriptionItem[]>("list_az_subscriptions");
    showNotice(`已加载 ${ui.subscriptions.length} 个订阅`);
  } catch (e) {
    showNotice(`拉取订阅失败: ${String(e)}`);
  } finally {
    ui.loadingSubs = false;
    render();
  }
}

async function doSelectSubscription(subId: string) {
  if (!subId || ui.busy) return;
  ui.busy = true;
  render();
  try {
    const acc = await invoke<AzureAccountInfo>("select_az_subscription", { subscriptionId: subId });
    showNotice(`已切换至订阅: ${acc.subscription_name}`);
    await refreshDashboard(false, true);
  } catch (e) {
    showNotice(`切换订阅失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

async function doScanVms() {
  if (ui.loadingVms) return;
  ui.loadingVms = true;
  render();
  try {
    ui.vms = await invoke<AzureVmItem[]>("list_az_vms");
    showNotice(`扫描到 ${ui.vms.length} 台虚拟机`);
  } catch (e) {
    showNotice(`扫描 VM 失败: ${String(e)}`);
  } finally {
    ui.loadingVms = false;
    render();
  }
}

async function doBindVm(rg: string, vmName: string) {
  if (ui.busy) return;
  ui.busy = true;
  render();
  try {
    const net = await invoke<{ current_ip: string; nic_name: string }>("select_az_vm", {
      resourceGroup: rg,
      vmName,
    });
    showNotice(`已绑定 ${vmName}（IP: ${net.current_ip || "未分配"}）`);
    await refreshDashboard(false, true);
    void invoke<BillingSnapshot>("refresh_billing").catch(() => null);
  } catch (e) {
    showNotice(`绑定 VM 失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

async function doScanOrphans() {
  if (ui.loadingOrphans) return;
  ui.loadingOrphans = true;
  render();
  try {
    ui.orphans = await invoke<OrphanPipItem[]>("list_orphan_pips");
    showNotice(
      ui.orphans.length === 0 ? "没有发现未绑定的闲置公网 IP" : `发现 ${ui.orphans.length} 个闲置公网 IP`
    );
  } catch (e) {
    showNotice(`扫描失败: ${String(e)}`);
  } finally {
    ui.loadingOrphans = false;
    render();
  }
}

async function doDeleteOrphan(rg: string, pipName: string) {
  if (ui.busy) return;
  ui.busy = true;
  render();
  try {
    const msg = await invoke<string>("cleanup_orphan_pip", { resourceGroup: rg, pipName });
    showNotice(msg);
    ui.orphans = ui.orphans.filter((x) => !(x.resource_group === rg && x.name === pipName));
  } catch (e) {
    showNotice(`删除失败: ${String(e)}`);
  } finally {
    ui.busy = false;
    render();
  }
}

async function doTestProxyPort() {
  if (ui.testingProxy) return;
  syncDraftFromDom();
  ui.testingProxy = true;
  ui.proxyTestOk = null;
  ui.proxyTestMsg = "正在经代理端口测试 Google 204...";
  render();
  try {
    if (ui.draft && ui.snap && ui.draft.probe_proxy_url !== ui.snap.config.probe_proxy_url) {
      await saveCurrentSettings("已更新代理端口，正在测试...");
    }
    const res = await invoke<ProbeResult>("test_proxy_port");
    ui.proxyTestOk = res.ok;
    ui.proxyTestMsg = res.message;
    showNotice(res.message);
  } catch (e) {
    const err = `代理端口测试失败: ${String(e)}`;
    ui.proxyTestOk = false;
    ui.proxyTestMsg = err;
    showNotice(err);
  } finally {
    ui.testingProxy = false;
    render();
  }
}

async function doTestDirectProxy() {
  if (ui.testingDirect) return;
  syncDraftFromDom();
  ui.testingDirect = true;
  ui.directTestOk = null;
  ui.directTestMsg = "正在经直连端口探测国内基线...";
  render();
  try {
    // Only persist if the proxy URL actually changed
    if (ui.draft && ui.snap && ui.draft.azure_direct_proxy !== ui.snap.config.azure_direct_proxy) {
      await saveCurrentSettings("已更新直连端口，正在测试...");
    }
    const msg = await invoke<string>("test_direct_proxy");
    ui.directTestOk = true;
    ui.directTestMsg = msg;
    showNotice(msg);
  } catch (e) {
    const err = `直连不可用: ${String(e)}`;
    ui.directTestOk = false;
    ui.directTestMsg = err;
    showNotice(err);
  } finally {
    ui.testingDirect = false;
    render();
  }
}

async function doInjectNodeProbePort() {
  if (ui.injectingProbe) return;
  syncDraftFromDom();
  ui.injectingProbe = true;
  ui.proxyTestOk = null;
  ui.proxyTestMsg = "正在为当前 Azure 节点注入 Clash 专用判定端口...";
  render();
  try {
    const out = await invoke<DirectPortOutcome>("ensure_clash_node_probe_port");
    ui.proxyTestOk = true;
    ui.proxyTestMsg = out.message;
    showNotice(out.message);
    await refreshDashboard(false, true);
  } catch (e) {
    const err = `注入专用判定端口失败: ${String(e)}`;
    ui.proxyTestOk = false;
    ui.proxyTestMsg = err;
    showNotice(err);
  } finally {
    ui.injectingProbe = false;
    render();
  }
}

async function doMatchClashNode() {
  if (ui.matchingNode) return;
  ui.matchingNode = true;
  ui.clashMatchOk = null;
  ui.clashMatchMsg = "正在按 VM 公网 IP 扫描 Clash 节点...";
  render();
  try {
    const res = await invoke<NodeMatchOutcome>("match_clash_node_by_vm_ip");
    ui.clashMatchOk = res.matched;
    ui.clashMatchMsg = res.message;
    showNotice(res.message);
    await refreshDashboard(false, true);
  } catch (e) {
    const err = `匹配失败: ${String(e)}`;
    ui.clashMatchOk = false;
    ui.clashMatchMsg = err;
    showNotice(err);
  } finally {
    ui.matchingNode = false;
    render();
  }
}

async function doInjectDirectPort() {
  if (ui.injectingDirect) return;
  syncDraftFromDom();
  ui.injectingDirect = true;
  ui.directTestOk = null;
  ui.directTestMsg = "正在检测或向 Clash 注入直连端口...";
  render();
  try {
    const out = await invoke<DirectPortOutcome>("ensure_clash_direct_port");
    ui.directTestOk = true;
    ui.directTestMsg = out.message;
    showNotice(out.message);
    await refreshDashboard(false, true);
  } catch (e) {
    const err = `自动注入失败: ${String(e)}`;
    ui.directTestOk = false;
    ui.directTestMsg = err;
    showNotice(err);
  } finally {
    ui.injectingDirect = false;
    render();
  }
}

async function doToggleAutostart() {
  if (!ui.snap) return;
  try {
    const msg = await invoke<string>("toggle_autostart", { enabled: !ui.snap.autostart });
    showNotice(msg);
    await refreshDashboard(false, false);
  } catch (e) {
    showNotice(`设置失败: ${String(e)}`);
  }
}

async function doCreateShortcut() {
  try {
    const msg = await invoke<string>("create_desktop_shortcut");
    showNotice(msg);
  } catch (e) {
    showNotice(`创建失败: ${String(e)}`);
  }
}

async function openLogsModal() {
  try {
    ui.logs = await invoke<string[]>("get_logs");
  } catch {
    ui.logs = [];
  }
  ui.showLogs = true;
  render();
  const pre = document.querySelector(".log-pre");
  if (pre) pre.scrollTop = pre.scrollHeight;
}

// ========================== Render Helpers ==========================

function renderStatusBadge(snap: DashboardSnapshot): string {
  if (snap.swapping) {
    return `<span class="status-badge warn"><span class="dot"></span>正在换 IP</span>`;
  }
  if (!snap.az_cli.installed) {
    return `<span class="status-badge dim"><span class="dot"></span>未装 CLI</span>`;
  }
  if (!snap.az_account.logged_in) {
    return `<span class="status-badge warn"><span class="dot"></span>待授权</span>`;
  }
  if (snap.watchdog.state === "campus_offline" || snap.last_probe?.baseline_ok === false) {
    return `<span class="status-badge warn"><span class="dot"></span>直连离线</span>`;
  }
  if (snap.last_probe) {
    if (snap.last_probe.ok) {
      return `<span class="status-badge good"><span class="dot"></span>连通正常</span>`;
    }
    return `<span class="status-badge bad"><span class="dot"></span>连通异常</span>`;
  }
  if (!snap.config.azure_target.vm_name) {
    return `<span class="status-badge dim"><span class="dot"></span>待选 VM</span>`;
  }
  return `<span class="status-badge good"><span class="dot"></span>已就绪</span>`;
}

function renderWatchdogChip(wd: WatchdogStatus): string {
  if (wd.state === "off") return `<span class="chip dim" id="wd-chip">已关闭</span>`;
  if (wd.state === "unconfigured") return `<span class="chip warn" id="wd-chip">待授权/选VM</span>`;
  if (wd.state === "unconfigured_clash") return `<span class="chip warn" id="wd-chip">待选 Clash 节点</span>`;
  if (wd.state === "probing") return `<span class="chip" id="wd-chip">探测中...</span>`;
  if (wd.state === "retrying") return `<span class="chip warn" id="wd-chip">异常·复检中</span>`;
  if (wd.state === "swapping") return `<span class="chip warn" id="wd-chip">正在换 IP...</span>`;
  if (wd.state === "campus_offline") {
    return `<span class="chip warn" id="wd-chip">直连离线 · ${fmtSec(ui.countdownSec)}</span>`;
  }
  if (wd.state === "cooldown") {
    return `<span class="chip warn" id="wd-chip">冷却中 · ${fmtSec(ui.countdownSec)}</span>`;
  }
  if (wd.state === "tripped") {
    return `<span class="chip bad clickable" id="btn-reset-circuit" title="点击解除熔断">已熔断 · 点击恢复</span>`;
  }
  return `<span class="chip" id="wd-chip">守护中 · ${fmtSec(ui.countdownSec)}</span>`;
}

function fmtCompactNum(v: number): string {
  const rounded = Math.round(v * 10) / 10;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

function actualTraffic(gb: number | null): string {
  if (gb == null) return "--";
  return gb > 0 && gb < 0.01 ? "<0.01G" : gb.toFixed(2) + "G";
}

function actualCost(amount: number | null, symbol: string): string {
  if (amount == null) return "--";
  if (amount !== 0 && Math.abs(amount) < 0.01) {
    return symbol + (amount < 0 ? " >-0.01" : " <0.01");
  }
  return symbol + " " + amount.toFixed(2);
}

function splitExpiryDate(raw: string): { line1: string; line2: string } {
  const s = raw.trim();
  if (!s) return { line1: "--", line2: "" };
  const parts = s.replace(/\//g, "-").split("-").filter(Boolean);
  if (parts.length >= 3) {
    const y = parts[0];
    const m = String(Number(parts[1]) || parts[1]);
    const d = String(Number(parts[2]) || parts[2]);
    return { line1: y, line2: `${m}/${d}` };
  }
  return { line1: s, line2: "" };
}

function getCostPaceMeta(b: BillingSnapshot): {
  label: string;
  chipCls: string;
  valueCls: string;
} {
  if (b.month_cost == null || b.projected_month_cost == null) {
    return { label: "待刷新", chipCls: "dim", valueCls: "dim" };
  }
  if (b.cost_level === "bad") {
    return { label: "已超月预算", chipCls: "bad", valueCls: "bad" };
  }
  if (b.dynamic_monthly_budget != null && b.fixed_cost > b.dynamic_monthly_budget) {
    return { label: "固定费超预算", chipCls: "warn", valueCls: "warn" };
  }
  if (b.cost_overspeed) {
    return { label: "消费超速", chipCls: "bad", valueCls: b.cost_level === "normal" ? "" : "warn" };
  }
  if (b.cost_level === "normal") {
    return { label: "正常", chipCls: "good", valueCls: "" };
  }
  return { label: "高于固定费", chipCls: "warn", valueCls: "warn" };
}

function fmtMoneyUnit(v: number, b: BillingSnapshot): string {
  const cur = (b.raw_currency || "").toUpperCase();
  if (cur === "CNY" || cur === "RMB") {
    return `${fmtCompactNum(v)} 元`;
  }
  return `${b.currency_symbol || "$"} ${fmtCompactNum(v)}`;
}

function getExpiryForecast(b: BillingSnapshot): {
  headline: string;
  subline: string;
  chipCls: string;
} {
  if (!b.expiry_date) {
    return { headline: "未配置到期日", subline: "点击进入「费用」页刷新或填写", chipCls: "dim" };
  }
  if (b.remaining_days == null) {
    return { headline: `到期日 ${b.expiry_date}`, subline: "无法解析剩余天数", chipCls: "dim" };
  }
  if (b.remaining_days <= 0) {
    return { headline: "已到期", subline: `到期日 ${b.expiry_date}`, chipCls: "bad" };
  }
  if (b.balance == null) {
    return { headline: `剩余 ${b.remaining_days} 天`, subline: "刷新余额后可评估可用时长", chipCls: "dim" };
  }
  if (b.balance <= 0) {
    return { headline: "余额已耗尽", subline: `距到期还剩 ${b.remaining_days} 天`, chipCls: "bad" };
  }
  const elapsed = b.cycle_elapsed_days;
  const a = b.projected_month_cost;
  const c = b.dynamic_monthly_budget;
  if (a == null || c == null) {
    return { headline: `剩余 ${b.remaining_days} 天`, subline: "刷新本月费用后自动预测", chipCls: "dim" };
  }
  if (a <= 0.01 || a <= c) {
    const runwayNote =
      b.estimated_runway_days != null
        ? `剩余 ${b.remaining_days} 天 · 按当前速率可撑约 ${b.estimated_runway_days} 天`
        : `剩余 ${b.remaining_days} 天 · 按当前速率余额充裕`;
    return { headline: "预计可正常使用结束", subline: runwayNote, chipCls: "good" };
  }
  if (elapsed < 3 && (b.month_cost == null || b.month_cost <= c)) {
    return {
      headline: `剩余 ${b.remaining_days} 天`,
      subline: `账单已覆盖 ${elapsed} 天`,
      chipCls: "dim",
    };
  }
  const runway = b.estimated_runway_days ?? 0;
  const exhaustNote = b.estimated_exhaust_date
    ? `约 ${b.estimated_exhaust_date} 耗尽（剩余 ${b.remaining_days} 天）`
    : `预计仅够约 ${runway} 天（剩余 ${b.remaining_days} 天）`;
  return { headline: `按当前速率约可用 ${runway} 天`, subline: exhaustNote, chipCls: "bad" };
}

function renderMetricsCard(snap: DashboardSnapshot): string {
  const b = snap.billing;
  const sym = b.currency_symbol || "¥";

  const usedGb = b.traffic_used_gb;
  const freeGb = b.traffic_free_gb || 100;
  const trafficMain = actualTraffic(usedGb);
  const trafficSub = `${fmtCompactNum(freeGb)}G`;
  const trafficCls =
    usedGb == null
      ? "dim"
      : usedGb >= freeGb
      ? "bad"
      : usedGb >= freeGb * 0.8
      ? "warn"
      : "";

  const monthCost = b.month_cost;
  const fixedCost = b.fixed_cost;
  const costMain = actualCost(monthCost, sym);
  const costSub = `月费 ${sym}${fmtCompactNum(fixedCost)}`;
  const pace = getCostPaceMeta(b);
  const costCls = pace.valueCls;

  const balMain = actualCost(b.balance, sym);
  const balSub =
    b.dynamic_monthly_budget != null ? `${sym} ${fmtCompactNum(b.dynamic_monthly_budget)}/月` : "";
  const balCls = b.balance == null ? "dim" : b.balance < 50 ? "bad" : "good";

  const exp = splitExpiryDate(b.expiry_date);
  const expCls = exp.line1 === "--" ? "dim" : "";

  const spinning = snap.refreshing_billing;
  const projTrafficText =
    b.projected_month_traffic_gb != null ? `${fmtCompactNum(b.projected_month_traffic_gb)}G` : "--";
  const budgetTrafficText =
    b.budget_monthly_traffic_gb != null ? `${fmtCompactNum(b.budget_monthly_traffic_gb)}G` : "--";
  const projCostUnit =
    b.projected_month_cost != null ? fmtMoneyUnit(b.projected_month_cost, b) : "--";
  const budgetCostUnit =
    b.dynamic_monthly_budget != null ? fmtMoneyUnit(b.dynamic_monthly_budget, b) : "--";
  const expForecast = getExpiryForecast(b);

  return `
    <section class="card metrics-card" id="btn-open-billing">
      <button class="card-refresh-btn ${spinning ? "spinning" : ""}" id="btn-card-refresh-billing" title="${spinning ? "正在更新流量与费用..." : "立即刷新流量与费用"}" ${spinning ? "disabled" : ""}>
        <svg class="${spinning ? "spin" : ""}" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
          <path d="M21 12a9 9 0 1 1-2.64-6.36"></path>
          <polyline points="21 3 21 9 15 9"></polyline>
        </svg>
      </button>
      <div class="metrics-grid">
        <div class="metric-col has-popover pop-left">
          <span class="metric-label">流量</span>
          <div class="metric-vals">
            <span class="metric-main ${trafficCls}">${esc(trafficMain)}</span>
            <span class="metric-sub">${esc(trafficSub)}</span>
          </div>
          <div class="metric-popover" role="tooltip">
            <div class="mp-line">预计本月使用 <b>${esc(projTrafficText)}</b></div>
            <div class="mp-line">根据余额计算每月可用 <b>${esc(budgetTrafficText)}</b></div>
          </div>
        </div>
        <div class="metric-col has-popover">
          <span class="metric-label">本月使用</span>
          <div class="metric-vals">
            <span class="metric-main-row">
              <span class="metric-main ${costCls}">${esc(costMain)}</span>
              ${b.cost_overspeed ? `<span class="cost-alert-badge" aria-label="消费超速">!</span>` : ""}
            </span>
            <span class="metric-sub">${esc(costSub)}</span>
          </div>
          <div class="metric-popover" role="tooltip">
            <div class="mp-head">
              <b>费用节奏</b>
              <span class="mp-tag ${pace.chipCls}">${esc(pace.label)}</span>
            </div>
            <div class="mp-line">预计本月使用 <b>${esc(projCostUnit)}</b></div>
            <div class="mp-line">每月最多用 <b>${esc(budgetCostUnit)}</b> 可撑到到期日</div>
          </div>
        </div>
        <div class="metric-col has-popover">
          <span class="metric-label">余额</span>
          <div class="metric-vals">
            <span class="metric-main ${balCls}">${esc(balMain)}</span>
            ${balSub ? `<span class="metric-sub">${esc(balSub)}</span>` : ""}
          </div>
          <div class="metric-popover" role="tooltip">
            <div class="mp-line">预计每月可用 <b>${esc(budgetCostUnit)}</b></div>
            ${
              b.remaining_days != null && b.remaining_days > 0
                ? `<div class="mp-sub">${
                    b.remaining_days < b.cycle_days
                      ? `剩余 ${b.remaining_days} 天 · 按当前余额封顶`
                      : `按剩余 ${b.remaining_days} 天动态折算`
                  }</div>`
                : ""
            }
          </div>
        </div>
        <div class="metric-col has-popover pop-right">
          <span class="metric-label">到期日</span>
          <div class="metric-vals">
            <span class="metric-main ${expCls}">${esc(exp.line1)}</span>
            ${exp.line2 ? `<span class="metric-sub">${esc(exp.line2)}</span>` : ""}
          </div>
          <div class="metric-popover" role="tooltip">
            <div class="mp-line"><span class="mp-dot ${expForecast.chipCls}"></span><b>${esc(expForecast.headline)}</b></div>
            <div class="mp-sub">${esc(expForecast.subline)}</div>
          </div>
        </div>
      </div>
    </section>
  `;
}

function fmtEpochShort(epochSec: number): string {
  if (!epochSec || epochSec <= 0) return "--";
  const dt = new Date(epochSec * 1000);
  const mm = String(dt.getMonth() + 1).padStart(2, "0");
  const dd = String(dt.getDate()).padStart(2, "0");
  const hh = String(dt.getHours()).padStart(2, "0");
  const mi = String(dt.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function renderGuideBar(snap: DashboardSnapshot): string {
  const stepAz = snap.az_cli.installed && snap.az_account.logged_in;
  const stepVm = Boolean(snap.config.azure_target.vm_name && snap.config.azure_target.resource_group);
  const stepWd = snap.watchdog.interval_min > 0 || snap.watchdog.auto_rotate_hours > 0;
  const vmIp = snap.config.azure_target.last_known_ip;
  const stepClash =
    snap.clash.verge_found &&
    snap.clash.mihomo_running &&
    snap.clash.matched_node_in_active &&
    (!vmIp || snap.clash.node_current_ip === vmIp);

  const steps = [
    { id: "guide-az", label: "Azure登录", done: stepAz, tip: "前往 CLI 模块安装并登录 Azure 账号" },
    { id: "guide-vm", label: "绑定VM", done: stepVm, tip: "前往 CLI 模块扫描并绑定目标虚拟机" },
    { id: "guide-wd", label: "设置守护", done: stepWd, tip: "前往守护模块开启断网守护或定时轮换" },
    { id: "guide-clash", label: "Clash节点", done: stepClash, tip: "前往 Clash 模块确认待同步的节点" },
  ];

  return `
    <nav class="guide-bar" aria-label="配置指引">
      ${steps
        .map(
          (st, idx) => `
        <button class="guide-step ${st.done ? "done" : ""}" id="${st.id}" title="${esc(st.tip)}">
          <span class="g-ico">${st.done ? "✓" : String(idx + 1)}</span>
          <span>${st.label}</span>
        </button>
        ${idx < steps.length - 1 ? `<span class="guide-arrow ${st.done ? "done" : ""}">›</span>` : ""}
      `
        )
        .join("")}
    </nav>
  `;
}

function renderHome(snap: DashboardSnapshot): string {
  const target = snap.config.azure_target;
  const displayIp = target.last_known_ip || snap.clash.node_current_ip || "未读取到 IP";
  const hasRealIp = Boolean(target.last_known_ip || snap.clash.node_current_ip);
  const vmBound = Boolean(target.vm_name && target.resource_group);

  const probe = snap.last_probe;
  const probeText = ui.probing
    ? "正在测 Google 204..."
    : probe
    ? probe.message
    : "尚未检测，点击测试 Google 204";
  const probeClass = ui.probing
    ? "dim"
    : !probe
    ? "dim"
    : probe.ok
    ? ""
    : probe.baseline_ok === false
    ? "warn"
    : "bad";

  const clashNode = snap.clash.node_name || snap.config.clash.node_name;
  const clashIp = snap.clash.node_current_ip;
  let clashBadge = `<span class="chip dim">未检测</span>`;
  if (!snap.clash.verge_found) {
    clashBadge = `<span class="chip bad">未找到目录</span>`;
  } else if (!snap.clash.mihomo_running) {
    clashBadge = `<span class="chip warn">内核未运行</span>`;
  } else if (!snap.clash.matched_node_in_active) {
    clashBadge = `<span class="chip warn">未匹配</span>`;
  } else if (target.last_known_ip && clashIp && target.last_known_ip !== clashIp) {
    clashBadge = `<span class="chip warn">待同步</span>`;
  } else if (clashIp) {
    clashBadge = `<span class="chip good">已同步</span>`;
  }

  const azDot = !snap.az_cli.installed ? "bad" : snap.az_account.logged_in ? "good" : "warn";
  const azLabel = !snap.az_cli.installed
    ? "Azure CLI 未安装"
    : snap.az_account.logged_in
    ? `Azure 已授权`
    : "Azure 待登录";

  const intervals = [
    { v: 0, l: "关" },
    { v: 1, l: "1分" },
    { v: 2, l: "2分" },
    { v: 5, l: "5分" },
    { v: 10, l: "10分" },
    { v: 30, l: "30分" },
  ];

  const vmChip = vmBound
    ? `<span class="chip clickable" id="btn-jump-target" title="${esc(target.resource_group)}/${esc(target.vm_name)}">${esc(target.vm_name)} · ${esc(target.location || "Azure")}</span>`
    : `<span class="chip warn clickable" id="btn-jump-target">点击绑定 VM</span>`;

  return `
    <header class="app-header">
      <div class="brand">
        <button class="brand-icon" id="btn-create-shortcut" title="点击创建桌面快捷方式">
          <img class="brand-icon-img" src="${appIcon}" alt="AzureIP Guard" />
        </button>
        <div class="brand-text">
          <h1>AzureIP Guard</h1>
          <small>AZURE IP WATCHDOG</small>
        </div>
      </div>
      <div class="header-right">
        ${renderStatusBadge(snap)}
        <button class="link-btn" id="btn-open-logs">查看运行日志</button>
      </div>
    </header>

    <main class="home-body">
      <div class="action-grid">
        <button class="act-btn" id="btn-probe-top" ${ui.probing || snap.swapping ? "disabled" : ""}>${ui.probing ? "检测中..." : "立即检测"}</button>
        <button class="act-btn primary" id="btn-swap-now" ${snap.swapping || !vmBound || !snap.az_account.logged_in ? "disabled" : ""}>${snap.swapping ? "更换中..." : "手动换 IP"}</button>
        <button class="act-btn" id="btn-sync-clash" ${ui.syncingClash || snap.swapping || !hasRealIp ? "disabled" : ""}>${ui.syncingClash ? "同步中..." : "同步 Clash"}</button>
      </div>

      <section class="card">
        <div class="card-head">
          <span class="card-title">当前 IP 与连通性</span>
          ${vmChip}
        </div>
        <div class="kv-row">
          <span class="kv-label">公网 IP</span>
          <input class="mono-input" readonly value="${esc(displayIp)}" />
          <button class="small-btn" id="btn-copy-ip" ${hasRealIp ? "" : "disabled"}>复制</button>
          <button class="small-btn ghost" id="btn-refresh-ip" ${ui.busy || !vmBound || !snap.az_account.logged_in ? "disabled" : ""} title="从 Azure 读取实时公网 IP">刷新</button>
        </div>
        <div class="probe-row">
          <span class="kv-label">连通性</span>
          <span class="probe-text ${probeClass}" title="${esc(probeText)}">${esc(probeText)}</span>
          <button class="small-btn" id="btn-probe" ${ui.probing || snap.swapping ? "disabled" : ""}>${ui.probing ? "..." : "测试"}</button>
        </div>
        <div class="probe-row">
          <span class="kv-label">Clash</span>
          <span class="probe-text ${clashIp ? "" : "dim"}" title="${esc(clashNode)} (${esc(clashIp)})">${esc(clashNode)}${clashIp ? ` · ${esc(clashIp)}` : ""}</span>
          ${clashBadge}
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">自动换 IP 守护</span>
          ${renderWatchdogChip(snap.watchdog)}
        </div>
        <div class="seg-group">
          ${intervals
            .map(
              (item) =>
                `<button class="seg-btn ${snap.watchdog.interval_min === item.v ? "active" : ""}" data-wd="${item.v}">${item.l}</button>`
            )
            .join("")}
        </div>
        <div class="wd-meta">
          <span>上次 ${esc(snap.watchdog.last_check_time)} ${esc(snap.watchdog.last_check_result)}</span>
          <span>今日 ${snap.watchdog.swaps_today}/${snap.watchdog.max_swaps_per_day} · 累计 ${snap.watchdog.total_swaps} 次</span>
        </div>
      </section>

      ${renderMetricsCard(snap)}

      <div class="dual-action-row">
        <button class="dual-btn ${snap.az_account.logged_in ? "active" : ""}" id="btn-open-az">
          <span class="dot-ind ${azDot}"></span>
          <span>${esc(azLabel)}</span>
        </button>
        <button class="dual-btn ${snap.autostart ? "active" : ""}" id="btn-autostart">
          <span class="dot-ind"></span>
          <span>${snap.autostart ? "已开机自启" : "开机自启"}</span>
        </button>
      </div>

      ${renderGuideBar(snap)}
    </main>

    <footer class="app-footer">
      <div class="footer-left">
        <button class="adv-btn" id="btn-open-settings">模块与设置</button>
        <span class="notice-text ${ui.notice ? "show" : ""}" id="notice-el">${esc(ui.notice)}</span>
      </div>
      <div class="footer-right">
        <button class="ver-stack ver-btn" id="btn-ver-about" title="查看版本与更新">
          <span class="ver-line bridge">guard:v${esc(snap.app_version)}</span>
          <span class="ver-line core">${snap.az_cli.installed ? `az:v${esc(snap.az_cli.version)}` : "az:未安装"}</span>
        </button>
        <button class="icon-btn" id="btn-check-all-updates" title="检查 Guard 与 Azure CLI 更新" ${ui.checkingGuardUpdate || ui.checkingAzUpdate || ui.updatingGuard ? "disabled" : ""}>
          <svg class="${ui.checkingGuardUpdate || ui.checkingAzUpdate ? "spin" : ""}" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M21 12a9 9 0 1 1-2.64-6.36"></path>
            <polyline points="21 3 21 9 15 9"></polyline>
          </svg>
        </button>
      </div>
    </footer>
  `;
}

function renderSettings(snap: DashboardSnapshot, d: AppConfig): string {
  const tabs: { id: SettingsTab; label: string }[] = [
    { id: "cli", label: "CLI" },
    { id: "net", label: "连通" },
    { id: "watchdog", label: "守护" },
    { id: "billing", label: "费用" },
    { id: "clash", label: "Clash" },
    { id: "subs", label: "订阅" },
    { id: "history", label: "关于" },
  ];

  let body = "";

  if (ui.tab === "cli") {
    const cli = snap.az_cli;
    const acc = snap.az_account;
    const t = snap.config.azure_target;
    body = `
      <section class="card">
        <div class="card-head">
          <span class="card-title">Azure CLI 运行环境</span>
          <span class="chip ${cli.installed ? "good" : "bad"}">${cli.installed ? `v${esc(cli.version)}` : "未安装"}</span>
        </div>
        <div class="info-kv">
          <span class="k">执行路径</span>
          <span class="v" title="${esc(cli.az_path || "未检测到")}">${esc(cli.az_path || "未检测到")}</span>
        </div>
        ${
          snap.install_progress
            ? `<div class="progress-banner">${esc(snap.install_progress)}</div>`
            : ""
        }
        <div class="btn-row">
          <button class="small-btn primary-sm" id="btn-install-az" ${snap.installing_az ? "disabled" : ""}>${snap.installing_az ? "正在安装..." : cli.installed ? "重新安装 / 升级 MSI" : "一键安装 Azure CLI"}</button>
          <button class="small-btn ghost" id="btn-detect-az" ${ui.refreshingAll ? "disabled" : ""}>重新检测</button>
        </div>
        <span class="field-hint">自动经「连通」中的直连端口下载微软官方 64 位 MSI 并安装（需 UAC 确认）。</span>
      </section>

      <section class="card" id="sec-az-auth">
        <div class="card-head">
          <span class="card-title">账号授权与订阅</span>
          <span class="chip ${acc.logged_in ? "good" : "warn"}">${acc.logged_in ? "已授权" : "未登录"}</span>
        </div>
        ${
          acc.logged_in
            ? `
          <div class="info-kv"><span class="k">登录账号</span><span class="v" title="${esc(acc.user_name)}">${esc(acc.user_name)}</span></div>
          <div class="info-kv"><span class="k">当前订阅</span><span class="v" title="${esc(acc.subscription_name)}">${esc(acc.subscription_name)}</span></div>
          <div class="info-kv"><span class="k">订阅状态</span><span class="v">${esc(acc.state || "Enabled")}</span></div>
        `
            : `<span class="field-hint">${esc(acc.error || "请先点击下方按钮登录 Azure 账号。")}</span>`
        }
        <div class="field-group" style="margin-top:8px">
          <label class="field-label">租户 ID / 目录域名（可选）</label>
          <input class="mono-input" style="width:100%" id="inp-az-tenant" value="${esc(d.azure_tenant)}" placeholder="留空自动识别，或填 Tenant ID / example.edu" />
        </div>
        <div class="btn-row">
          <button class="small-btn primary-sm" id="btn-az-login-browser" ${!cli.installed || ui.loggingIn ? "disabled" : ""}>${ui.loggingIn ? "授权中..." : "浏览器登录"}</button>
          <button class="small-btn" id="btn-az-login-device" ${!cli.installed || ui.loggingIn ? "disabled" : ""}>设备码登录</button>
          ${
            ui.loggingIn
              ? `<button class="small-btn danger-outline" id="btn-az-cancel-login">取消</button>`
              : acc.logged_in
              ? `<button class="small-btn danger-outline" id="btn-az-logout" ${ui.busy ? "disabled" : ""}>退出</button>`
              : ""
          }
        </div>
        <span class="field-hint">浏览器登录会拉起默认浏览器；若租户要求 MFA 双重验证将自动识别租户 ID 并重试。</span>
        ${
          acc.logged_in
            ? `
          <div class="btn-row">
            <button class="small-btn ghost" id="btn-load-subs" ${ui.loadingSubs ? "disabled" : ""}>${ui.loadingSubs ? "加载中..." : "切换订阅"}</button>
          </div>
          ${
            ui.subscriptions.length > 0
              ? `
            <div style="margin-top:8px">
              ${ui.subscriptions
                .map(
                  (sub) => `
                <div class="list-item ${sub.id === acc.subscription_id ? "active" : ""}">
                  <div class="list-main">
                    <b>${esc(sub.name)}</b>
                    <small>${esc(sub.id)} · ${esc(sub.state)}</small>
                  </div>
                  <button class="small-btn ${sub.id === acc.subscription_id ? "ghost" : ""}" data-sub-id="${esc(sub.id)}" ${sub.id === acc.subscription_id || ui.busy ? "disabled" : ""}>${sub.id === acc.subscription_id ? "当前" : "使用"}</button>
                </div>
              `
                )
                .join("")}
            </div>
          `
              : ""
          }
        `
            : ""
        }
      </section>

      <section class="card" id="sec-vm-bind">
        <div class="card-head">
          <span class="card-title">目标虚拟机</span>
          <span class="chip ${t.vm_name ? "good" : "warn"}">${t.vm_name ? esc(t.vm_name) : "未绑定"}</span>
        </div>
        ${
          t.vm_name
            ? `
          <div class="info-kv"><span class="k">资源组</span><span class="v">${esc(t.resource_group)}</span></div>
          <div class="info-kv"><span class="k">网卡 / 配置</span><span class="v">${esc(t.nic_name)} / ${esc(t.ip_config_name)}</span></div>
          <div class="info-kv"><span class="k">当前公网 IP</span><span class="v">${esc(t.last_known_ip || "未分配")}</span></div>
          <div class="info-kv"><span class="k">IP 资源名</span><span class="v" title="${esc(t.pip_name)}">${esc(t.pip_name || "无")}</span></div>
          <div class="info-kv"><span class="k">区域 / SKU</span><span class="v">${esc(t.location)} · ${esc(t.sku_name)}${t.zones.length ? ` · Zone ${t.zones.join(",")}` : ""}</span></div>
        `
            : `<span class="field-hint">登录完成后点击下方按钮自动扫描并一键绑定你的 Azure 虚拟机。</span>`
        }
        <div class="btn-row">
          <button class="small-btn primary-sm" id="btn-scan-vms" ${!acc.logged_in || ui.loadingVms ? "disabled" : ""}>${ui.loadingVms ? "扫描中..." : "扫描订阅内 VM"}</button>
          ${
            t.vm_name
              ? `<button class="small-btn ghost" id="btn-refresh-vm-net" ${ui.busy ? "disabled" : ""}>刷新详情</button>`
              : ""
          }
        </div>
        ${
          ui.vms.length > 0
            ? `
          <div style="margin-top:9px">
            ${ui.vms
              .map(
                (vm) => `
              <div class="list-item ${vm.name === t.vm_name && vm.resource_group === t.resource_group ? "active" : ""}">
                <div class="list-main">
                  <b>${esc(vm.name)} <span style="font-weight:500;color:var(--text-muted)">(${esc(vm.location)})</span></b>
                  <small>${esc(vm.resource_group)} · ${esc(vm.public_ips || "无公网IP")} · ${esc(vm.power_state)}</small>
                </div>
                <button class="small-btn" data-vm-rg="${esc(vm.resource_group)}" data-vm-name="${esc(vm.name)}" ${ui.busy ? "disabled" : ""}>绑定</button>
              </div>
            `
              )
              .join("")}
          </div>
        `
            : ""
        }
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">闲置公网 IP 清理</span>
          <button class="small-btn ghost" id="btn-scan-orphans" ${!acc.logged_in || ui.loadingOrphans ? "disabled" : ""}>${ui.loadingOrphans ? "扫描中..." : "扫描"}</button>
        </div>
        ${
          ui.orphans.length === 0
            ? `<span class="field-hint">可随时扫描资源组中未绑定网卡的孤儿公网 IP 并一键彻底释放。</span>`
            : ui.orphans
                .map(
                  (p) => `
              <div class="list-item">
                <div class="list-main">
                  <b>${esc(p.name)} (${esc(p.ip_address)})</b>
                  <small>${esc(p.resource_group)} · ${esc(p.sku)} · ${esc(p.location)}</small>
                </div>
                <button class="small-btn danger-outline" data-orphan-rg="${esc(p.resource_group)}" data-orphan-name="${esc(p.name)}" ${ui.busy ? "disabled" : ""}>删除</button>
              </div>
            `
                )
                .join("")
        }
      </section>
    `;
  } else if (ui.tab === "net") {
    body = `
      <section class="card">
        <div class="card-head">
          <span class="card-title">代理端口与连通性探测</span>
          <span class="chip">${d.probe_mode === "proxy_port" ? "代理端口" : "节点 API"}</span>
        </div>
        <div class="radio-card ${d.probe_mode !== "proxy_port" ? "selected" : ""}" data-pmode="clash_node">
          <b>Clash 节点延迟 API（推荐）</b>
          <small>经 Mihomo 命名管道直测指定节点访问 Google 204，切换其它节点时也能准确监控目标节点存活。</small>
        </div>
        <div class="radio-card ${d.probe_mode === "proxy_port" ? "selected" : ""}" data-pmode="proxy_port">
          <b>经本地代理端口直测</b>
          <small>通过下方配置的本地代理端口请求 Google 204 判断 HTTP 204 状态码。</small>
        </div>
        <div class="field-group" style="margin-top:8px">
          <label class="field-label">节点专用代理判定端口</label>
          <div class="kv-row">
            <input class="mono-input" id="inp-probe-proxy" value="${esc(d.probe_proxy_url)}" placeholder="自动为 Azure 节点注入专用监听端口" />
            <button class="small-btn" id="btn-inject-probe" title="向 Clash 注入仅指向当前 Azure 节点的专用判定端口并热重载" ${ui.injectingProbe || !snap.clash.matched_node_in_active ? "disabled" : ""}>${ui.injectingProbe ? "注入中" : "专用端口"}</button>
            <button class="small-btn ghost" id="btn-test-proxy-port" ${ui.testingProxy ? "disabled" : ""}>${ui.testingProxy ? "测试中" : "测通"}</button>
          </div>
          ${
            ui.proxyTestMsg
              ? `<div class="inline-status ${ui.proxyTestOk === false ? "bad" : ""}">${esc(ui.proxyTestMsg)}</div>`
              : ""
          }
          <span class="field-hint">可注入专用于当前 Azure 节点的 Clash 监听端口，即使主界面切到其它节点也能独立准确判定连通性。</span>
        </div>
        <div class="field-grid-2">
          <div class="field-group">
            <label class="field-label">连通性测试 URL</label>
            <input class="text-input" id="inp-probe-url" value="${esc(d.probe_url)}" placeholder="http://www.gstatic.com/generate_204" />
          </div>
          <div class="field-group">
            <label class="field-label">单次超时（毫秒）</label>
            <input class="text-input" id="inp-probe-timeout" type="number" value="${d.probe_timeout_ms}" />
          </div>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">直连端口</span>
          <span class="chip ${d.azure_direct_proxy ? "good" : ""}">${d.azure_direct_proxy ? "直连端口" : "自动/系统直连"}</span>
        </div>
        <div class="field-group">
          <label class="field-label">Azure 直连端口</label>
          <div class="kv-row">
            <input class="mono-input" id="inp-direct-proxy" value="${esc(d.azure_direct_proxy)}" placeholder="留空自动检测或向 Clash 注入直连端口" />
            <button class="small-btn" id="btn-inject-direct" title="自动检测 Clash 现有直连端口；若不存在则自动注入并热重载" ${ui.injectingDirect ? "disabled" : ""}>${ui.injectingDirect ? "注入中" : "自动注入"}</button>
            <button class="small-btn ghost" id="btn-test-direct" ${ui.testingDirect ? "disabled" : ""}>${ui.testingDirect ? "测试中" : "测通"}</button>
          </div>
          ${
            ui.directTestMsg
              ? `<div class="inline-status ${ui.directTestOk === false ? "bad" : ""}">${esc(ui.directTestMsg)}</div>`
              : ""
          }
          <span class="field-hint">所有 az CLI 命令与基线自检走此端口。启动时若 Clash 无直连监听会自动注入并热重载，避免代理异常时被 TUN 阻断。</span>
        </div>
        <div class="toggle-line">
          <div>
            <b>直连基线自检</b>
            <small>换 IP 前先经直连端口确认本地网络通畅，断网时不误换</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-baseline" ${d.baseline_check_enabled ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <div class="field-group" style="margin-top:6px">
          <label class="field-label">基线测试 URL</label>
          <input class="text-input" id="inp-baseline-url" value="${esc(d.baseline_url)}" placeholder="http://connect.rom.miui.com/generate_204" />
        </div>
        <div class="field-grid-2">
          <div class="field-group">
            <label class="field-label">异常复检次数</label>
            <input class="text-input" id="inp-retry-count" type="number" min="1" max="5" value="${d.retry_count}" />
          </div>
          <div class="field-group">
            <label class="field-label">复检间隔（秒）</label>
            <input class="text-input" id="inp-retry-delay" type="number" min="3" max="60" value="${d.retry_delay_sec}" />
          </div>
        </div>
        <button class="save-btn" id="btn-save-settings" ${ui.busy ? "disabled" : ""}>保存连通性配置</button>
      </section>
    `;
  } else if (ui.tab === "watchdog") {
    const wd = snap.watchdog;
    const intervals = [
      { v: 0, l: "关" },
      { v: 1, l: "1分" },
      { v: 2, l: "2分" },
      { v: 5, l: "5分" },
      { v: 10, l: "10分" },
      { v: 30, l: "30分" },
    ];
    const rotateIntervals = [
      { h: 0, l: "关闭" },
      { h: 4, l: "4H" },
      { h: 12, l: "12H" },
      { h: 24, l: "1D" },
      { h: 72, l: "3D" },
      { h: 168, l: "7D" },
    ];
    const rotChip =
      wd.auto_rotate_hours === 0
        ? `<span class="chip dim">已关闭</span>`
        : !snap.az_account.logged_in || !snap.config.azure_target.vm_name
        ? `<span class="chip warn">待授权/选VM</span>`
        : `<span class="chip good">每 ${wd.auto_rotate_hours >= 24 ? `${wd.auto_rotate_hours / 24}D` : `${wd.auto_rotate_hours}H`}</span>`;

    body = `
      <section class="card">
        <div class="card-head">
          <span class="card-title">自动换 IP 守护</span>
          ${renderWatchdogChip(wd)}
        </div>
        <div class="seg-group">
          ${intervals
            .map(
              (item) =>
                `<button class="seg-btn ${wd.interval_min === item.v ? "active" : ""}" data-wd="${item.v}">${item.l}</button>`
            )
            .join("")}
        </div>
        <div class="wd-meta">
          <span>上次 ${esc(wd.last_check_time)} ${esc(wd.last_check_result)}</span>
          <span>今日 ${wd.swaps_today}/${wd.max_swaps_per_day} · 累计 ${wd.total_swaps} 次</span>
        </div>
        <div class="field-grid-2" style="margin-top:9px">
          <div class="field-group">
            <label class="field-label">换后冷却（分钟）</label>
            <input class="text-input" id="inp-cooldown-min" type="number" min="1" max="60" value="${d.cooldown_min}" />
          </div>
          <div class="field-group">
            <label class="field-label">每日换 IP 上限</label>
            <input class="text-input" id="inp-max-swaps" type="number" min="1" max="30" value="${d.max_swaps_per_day}" />
          </div>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">自动换 IP（定时轮换）</span>
          ${rotChip}
        </div>
        <div class="seg-group">
          ${rotateIntervals
            .map(
              (item) =>
                `<button class="seg-btn ${wd.auto_rotate_hours === item.h ? "active" : ""}" data-rot="${item.h}">${item.l}</button>`
            )
            .join("")}
        </div>
        <div class="wd-meta">
          <span>上次换 IP ${esc(snap.last_swap_time || "--")}</span>
          <span>下次轮换 ${wd.auto_rotate_hours > 0 ? esc(fmtEpochShort(wd.next_rotate_epoch)) : "已关闭"}</span>
        </div>
        <span class="field-hint">无论节点是否连通，只要距上次换 IP 达到设定周期且直连正常，便自动更换新 IP 并热重载 Clash。</span>
      </section>

      <section class="card">
        <div class="card-head"><span class="card-title">换 IP 策略</span></div>
        <div class="radio-card ${d.swap_strategy !== "create_first" ? "selected" : ""}" data-strategy="delete_first">
          <b>先删后建（立刻释放旧 IP）</b>
          <small>解绑并立即彻底删除旧公网 IP，3 秒后新建并绑定新 IP，不占双倍配额、不产生多余备份。</small>
        </div>
        <div class="radio-card ${d.swap_strategy === "create_first" ? "selected" : ""}" data-strategy="create_first">
          <b>先建后删（需单区域公网 IP 配额 ≥ 2）</b>
          <small>先申请新 IP 绑定到网卡，再删除旧 IP，切换瞬断时间更短且天然避免撞旧 IP。</small>
        </div>
        <div class="toggle-line" style="margin-top:6px">
          <div>
            <b>分配到相同 IP 时自动重试一次</b>
            <small>若先删后建恰好回收分配了同一个 IP，自动再释放重申一次</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-retry-same-ip" ${d.retry_if_same_ip ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <button class="save-btn" id="btn-save-settings" ${ui.busy ? "disabled" : ""}>保存守护与换 IP 策略</button>
      </section>
    `;
  } else if (ui.tab === "billing") {
    const b = snap.billing;
    const sym = b.currency_symbol || "$";
    const billingIntervals = [
      { h: 1, l: "1H" },
      { h: 4, l: "4H" },
      { h: 12, l: "12H" },
      { h: 24, l: "1D" },
      { h: 72, l: "3D" },
    ];
    const srcTag = (s: string) => {
      if (s === "monitor") return "Azure Monitor";
      if (s === "cost_api") return "Cost API";
      if (s === "usage_api") return "Usage API";
      if (s === "azure_api") return "Azure API";
      if (s === "calibrated" || s === "config") return "本地校准/配置";
      return "未获取";
    };
    const nextHint =
      b.updated_epoch > 0
        ? (() => {
            const nextMs = (b.updated_epoch + d.billing.refresh_interval_hours * 3600) * 1000;
            const dt = new Date(nextMs);
            const mm = String(dt.getMonth() + 1).padStart(2, "0");
            const dd = String(dt.getDate()).padStart(2, "0");
            const hh = String(dt.getHours()).padStart(2, "0");
            const mi = String(dt.getMinutes()).padStart(2, "0");
            return `下次自动更新 ${mm}-${dd} ${hh}:${mi}`;
          })()
        : "登录后自动按周期更新";

    const pace = getCostPaceMeta(b);
    const elapsedDays = b.cycle_elapsed_days;
    const fixedRef = b.fixed_cost + 1;
    const cutoff = (date: string | null) => date ? date.slice(5).replace("-", "/") : "--";
    const reported = (gb: number | null, cost: number | null) =>
      esc(actualTraffic(gb) + " · " + actualCost(cost, sym));
    const earlyOverspeedMuted =
      elapsedDays < 3 &&
      b.projected_month_cost != null &&
      b.dynamic_monthly_budget != null &&
      b.projected_month_cost > b.dynamic_monthly_budget &&
      (b.month_cost == null || b.month_cost <= b.dynamic_monthly_budget);
    const remDaysDesc =
      b.remaining_days == null
        ? "--"
        : b.remaining_days <= 0
        ? "已到期"
        : `${b.remaining_days} 天（至 ${b.expiry_date}）`;
    const budgetDetail =
      b.dynamic_monthly_budget == null
        ? "--（需余额与到期日）"
        : b.remaining_days != null && b.remaining_days > 0 && b.remaining_days < b.cycle_days
        ? `${sym} ${fmtCompactNum(b.dynamic_monthly_budget)} / 月（按余额封顶）`
        : `${sym} ${fmtCompactNum(b.dynamic_monthly_budget)} / 月`;

    const freeSrcLabel = b.traffic_free_source === "azure_api" ? "账单识别" : "默认兜底";
    const fixedSrcLabel = b.fixed_cost_source === "azure_api" ? "IP 按小时计费" : "配置折算";
    const egressSrcLabel = b.egress_price_source === "azure_api" ? "账单实测" : "官方区域价";
    const egressRateText =
      b.egress_unit_price > 0
        ? `${sym} ${b.egress_unit_price.toFixed(2)}/G (${egressSrcLabel})`
        : "--";

    body = `
      <section class="card">
        <div class="card-head">
          <span class="card-title">当前流量与账单</span>
          <span class="chip ${b.traffic_used_gb != null ? "good" : "dim"}">${b.updated_at ? esc(b.updated_at) : "未刷新"}</span>
        </div>
        <div class="info-kv"><span class="k">本周期流量</span><span class="v">${esc(actualTraffic(b.traffic_used_gb))} / ${fmtCompactNum(b.traffic_free_gb)}G (${freeSrcLabel})</span></div>
        <div class="info-kv"><span class="k">本月使用</span><span class="v">${esc(actualCost(b.month_cost, sym))} (${srcTag(b.cost_source)})</span></div>
        <div class="info-kv"><span class="k">截至今日 0 时（UTC）</span><span class="v">${reported(b.traffic_before_today_gb, b.cost_before_today)}</span></div>
        <div class="info-kv"><span class="k">今日已上报（UTC）</span><span class="v">${reported(b.traffic_today_gb, b.cost_today)}</span></div>
        ${b.charges ? `
          <div class="info-kv"><span class="k">已入账 · 静态公网 IPv4</span><span class="v">${esc(actualCost(b.charges.public_ip, sym))}</span></div>
          <div class="info-kv"><span class="k">已入账 · 带宽</span><span class="v">${esc(actualCost(b.charges.bandwidth, sym))}</span></div>
          ${b.charges.other !== 0 ? `<div class="info-kv"><span class="k">已入账 · 其他</span><span class="v">${esc(actualCost(b.charges.other, sym))}</span></div>` : ""}
        ` : ""}
        ${b.public_ips ? `<div class="info-kv"><span class="k">静态公网 IPv4</span><span class="v">${b.public_ips.allocated} 个 · ${b.public_ips.unbound} 个未绑定</span></div>` : ""}
        <div class="info-kv"><span class="k">预计本月固定费</span><span class="v">${sym} ${fmtCompactNum(b.fixed_cost)} (${fixedSrcLabel})</span></div>
        <div class="info-kv"><span class="k">超额流量单价</span><span class="v">${esc(egressRateText)}</span></div>
        <div class="info-kv"><span class="k">真实余额</span><span class="v">${esc(actualCost(b.balance, sym))} (${srcTag(b.balance_source)})</span></div>
        <div class="info-kv"><span class="k">到期日</span><span class="v">${esc(b.expiry_date || "--")} (${srcTag(b.expiry_source)})</span></div>
        ${b.status_note ? `<span class="field-hint">${esc(b.status_note)}</span>` : ""}
        <div class="btn-row">
          <button class="small-btn primary-sm" id="btn-refresh-billing" ${snap.refreshing_billing || !snap.az_account.logged_in ? "disabled" : ""}>${snap.refreshing_billing ? "刷新中..." : "立即刷新"}</button>
        </div>
        <div class="btn-row">
          <button class="small-btn ghost" id="btn-open-sponsorship">Sponsorships 余额页</button>
          <button class="small-btn ghost" id="btn-open-eduhub">Education Hub</button>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">消费节奏与动态预算</span>
          <span class="chip ${pace.chipCls}">${esc(pace.label)}</span>
        </div>
        <div class="info-kv"><span class="k">预测基准截至（UTC）</span><span class="v">流量 ${cutoff(b.traffic_through)} · 费用 ${cutoff(b.cost_through)}</span></div>
        <div class="info-kv"><span class="k">本周期 ${b.cycle_days} 天</span><span class="v">流量 ${b.traffic_elapsed_days} 天 · 费用 ${elapsedDays} 天</span></div>
        <div class="info-kv"><span class="k">预计本月流量</span><span class="v">${b.projected_month_traffic_gb != null ? `${fmtCompactNum(b.projected_month_traffic_gb)}G` : "--"} / 余额可用 ${b.budget_monthly_traffic_gb != null ? `${fmtCompactNum(b.budget_monthly_traffic_gb)}G` : "--"}</span></div>
        <div class="info-kv"><span class="k">预计本月花费</span><span class="v">${
          b.projected_month_cost != null
            ? `${sym} ${fmtCompactNum(b.projected_month_cost)}（${
                b.cost_projection_mode === "tiered"
                  ? "固定费＋按量费"
                  : "固定费＋已入账按量费"
              }）`
            : "--"
        }</span></div>
        <div class="info-kv"><span class="k">固定费参考线</span><span class="v">${sym} ${fmtCompactNum(fixedRef)}（固定费 + 1）</span></div>
        <div class="info-kv"><span class="k">剩余天数</span><span class="v">${esc(remDaysDesc)}</span></div>
        <div class="info-kv"><span class="k">每月可用预算</span><span class="v">${esc(budgetDetail)}</span></div>
        <div class="info-kv"><span class="k">到期可持续评估</span><span class="v">${esc(getExpiryForecast(b).headline)}</span></div>
        <div class="pace-legend">
          <span><i class="pl-dot normal"></i>深色：预计 &lt; 固定费+1</span>
          <span><i class="pl-dot warn"></i>黄色：预计 ≥ 固定费+1</span>
          <span><i class="pl-badge">!</i>超速：预计 &gt; 月预算</span>
          <span><i class="pl-dot bad"></i>红色：已花 &gt; 月预算</span>
        </div>
        ${
          earlyOverspeedMuted
            ? `<span class="field-hint">账单已覆盖 ${elapsedDays} 天，满 3 天后启用超速预警。</span>`
            : ""
        }
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">自动更新周期</span>
          <span class="chip">${d.billing.refresh_interval_hours >= 24 ? `${d.billing.refresh_interval_hours / 24}D` : `${d.billing.refresh_interval_hours}H`}</span>
        </div>
        <div class="seg-group seg-5">
          ${billingIntervals
            .map(
              (item) =>
                `<button class="seg-btn ${d.billing.refresh_interval_hours === item.h ? "active" : ""}" data-bh="${item.h}">${item.l}</button>`
            )
            .join("")}
        </div>
        <div class="wd-meta">
          <span>上次 ${esc(b.updated_at || "--:--:--")}</span>
          <span>${esc(nextHint)}</span>
        </div>
      </section>

      <section class="card">
        <div class="card-head"><span class="card-title">配额、固定扣费与兜底校准</span></div>
        <div class="field-grid-2">
          <div class="field-group">
            <label class="field-label">免费流量兜底 (G)</label>
            <input class="text-input" id="inp-free-gb" type="number" step="1" value="${d.billing.free_traffic_gb}" />
          </div>
          <div class="field-group">
            <label class="field-label">流量统计起始日</label>
            <input class="text-input" id="inp-billing-day" type="number" min="1" max="28" value="${d.billing.traffic_billing_day}" />
          </div>
        </div>
        <div class="field-group">
          <label class="field-label">固定月费兜底（USD）</label>
          <input class="text-input" id="inp-fixed-cost-usd" type="number" step="0.05" value="${d.billing.fixed_monthly_cost_usd}" placeholder="3.65" />
          <span class="field-hint">${
            b.fixed_cost_source === "azure_api"
              ? `按账单小时单价估算，本月固定费 ${sym} ${fmtCompactNum(b.fixed_cost)}。`
              : `固定费按配置折算，至少计入已入账的公网 IP 费用。`
          }</span>
        </div>
        <div class="field-grid-2">
          <div class="field-group">
            <label class="field-label">余额兜底校准（可选）</label>
            <input class="text-input" id="inp-manual-balance" type="number" step="0.5" value="${d.billing.manual_balance ?? ""}" placeholder="API 可用时无需填写" />
          </div>
          <div class="field-group">
            <label class="field-label">到期日兜底（可选）</label>
            <input class="text-input" id="inp-expiry-date" value="${esc(d.billing.expiry_date)}" placeholder="API 可用时无需填写" />
          </div>
        </div>
        <button class="save-btn" id="btn-save-settings" ${ui.busy ? "disabled" : ""}>保存费用与配额配置</button>
      </section>
    `;
  } else if (ui.tab === "clash") {
    const c = snap.clash;
    const vmIp = snap.config.azure_target.last_known_ip;
    const matchedProfiles = c.local_profiles.filter((p) => p.has_target_node);
    const nodeDetails =
      c.available_node_details && c.available_node_details.length > 0
        ? [...c.available_node_details].sort((a, b) => {
            const am = vmIp && a.server === vmIp ? 0 : 1;
            const bm = vmIp && b.server === vmIp ? 0 : 1;
            return am - bm;
          })
        : c.available_nodes.map((n) => ({ name: n, server: "" }));
    const hasSelectedInList = nodeDetails.some((n) => n.name === d.clash.node_name);
    const sameIpCount = vmIp ? nodeDetails.filter((n) => n.server === vmIp).length : 0;

    body = `
      <section class="card">
        <div class="card-head">
          <span class="card-title">Clash Verge Rev 状态</span>
          <span class="chip ${c.mihomo_running ? "good" : "bad"}">${c.mihomo_running ? `Mihomo ${esc(c.mihomo_version)}` : "未连接内核"}</span>
        </div>
        <div class="info-kv"><span class="k">活跃配置</span><span class="v">${esc(c.active_profile_name || "未识别")} (${esc(c.active_profile_file || "-")})</span></div>
        <div class="info-kv"><span class="k">命名管道</span><span class="v" title="${esc(c.pipe_name)}">${esc(c.pipe_name ? "已自动发现" : "未发现")}</span></div>
        <div class="info-kv"><span class="k">当前节点 IP</span><span class="v">${esc(c.matched_node_in_active ? c.node_current_ip : "未匹配节点")}</span></div>
        ${
          c.detected_node_probe_port
            ? `<div class="info-kv"><span class="k">节点专用端口</span><span class="v">127.0.0.1:${c.detected_node_probe_port}</span></div>`
            : ""
        }
        <div class="toggle-line" style="margin-top:4px">
          <div>
            <b>换 IP 后自动同步并热重载 Clash</b>
            <small>直接原地更新节点 server 字段（不产生 .bak 备份文件）</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-clash-enabled" ${d.clash.enabled ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">节点与同步配置</span>
          <button class="small-btn ghost" id="btn-match-clash-node" ${ui.matchingNode || !vmIp ? "disabled" : ""} title="按当前 VM 公网 IP 自动匹配 Clash 节点">${ui.matchingNode ? "匹配中..." : "按 VM IP 匹配"}</button>
        </div>
        <div class="field-group">
          <label class="field-label">目标节点名称</label>
          ${
            nodeDetails.length > 0
              ? `
            <select class="select-input" id="sel-clash-node" style="margin-bottom:6px">
              ${!hasSelectedInList ? `<option value="" selected>-- 请选择目标 Azure 节点 --</option>` : ""}
              ${nodeDetails
                .map((n) => {
                  const isVmMatch = Boolean(vmIp && n.server === vmIp);
                  const label = n.server
                    ? `${isVmMatch ? "★ 匹配 · " : ""}${n.name} (${n.server})`
                    : n.name;
                  return `<option value="${esc(n.name)}" ${n.name === d.clash.node_name ? "selected" : ""}>${esc(label)}</option>`;
                })
                .join("")}
            </select>
          `
              : ""
          }
          <input class="text-input" id="inp-clash-node" value="${esc(d.clash.node_name)}" placeholder="输入或从上方选择 Clash 节点名称" />
          ${
            ui.clashMatchMsg
              ? `<div class="inline-status ${ui.clashMatchOk === false ? "bad" : ""}">${esc(ui.clashMatchMsg)}</div>`
              : !c.matched_node_in_active && c.other_profile_ip_matches.length > 0
              ? `<span class="field-hint" style="color:var(--warn-fg)">当前活跃配置未找到同 IP 节点，但在配置「${esc(c.other_profile_ip_matches.join("、"))}」中发现了匹配节点。</span>`
              : !c.matched_node_in_active && vmIp
              ? `<span class="field-hint">未匹配到 IP 为 ${esc(vmIp)} 的节点：若节点填的是旧 IP，请下拉选中并点「立即同步测试」；若尚未导入，导入后点右上角「按 VM IP 匹配」。</span>`
              : sameIpCount > 1
              ? `<span class="field-hint">当前配置共有 ${sameIpCount} 个与 VM 同 IP 的节点，开启下方同 IP 联动后换 IP 时会一并更新。</span>`
              : ""
          }
        </div>
        <div class="field-group">
          <label class="field-label">Clash Verge 配置目录</label>
          <div class="kv-row">
            <input class="mono-input" id="inp-verge-dir" value="${esc(d.clash.verge_dir)}" />
            <button class="small-btn ghost" id="btn-open-clash-dir">打开</button>
          </div>
        </div>
        <div class="toggle-line">
          <div>
            <b>同时更新同配置中 IP 相同的其他节点</b>
            <small>同一台 Azure 搭建多协议节点（如 VLESS + Hy2）时一并替换</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-sync-same-ip" ${d.clash.sync_same_ip_nodes !== false ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <div class="toggle-line">
          <div>
            <b>同时同步其它含该节点的本地配置</b>
            <small>${matchedProfiles.map((p) => p.name).join("、") || "仅当前活跃配置"}</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-sync-extra" ${d.clash.sync_extra_profiles ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <div class="toggle-line">
          <div>
            <b>优先使用 Mihomo 命名管道热重载</b>
            <small>无需开启 9097 端口，直接兼容服务模式</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-reload-pipe" ${d.clash.reload_via_pipe ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <div class="toggle-line">
          <div>
            <b>热重载后仅断开该节点的旧连接</b>
            <small>加速重连新 IP，不影响直连和其它节点会话</small>
          </div>
          <label class="switch">
            <input type="checkbox" id="chk-close-conns" ${d.clash.close_stale_connections ? "checked" : ""} />
            <span class="slider"></span>
          </label>
        </div>
        <div class="field-grid-2" style="margin-top:6px">
          <div class="field-group">
            <label class="field-label">备用 HTTP 控制器（可选）</label>
            <input class="text-input" id="inp-http-ctrl" value="${esc(d.clash.http_controller_url)}" placeholder="http://127.0.0.1:9097" />
          </div>
          <div class="field-group">
            <label class="field-label">控制器 Secret（可选）</label>
            <input class="text-input" id="inp-http-secret" type="password" value="${esc(d.clash.http_controller_secret)}" placeholder="留空自动管道免密" />
          </div>
        </div>
        <div class="btn-row">
          <button class="small-btn primary-sm" id="btn-save-settings" ${ui.busy ? "disabled" : ""}>保存 Clash 设置</button>
          <button class="small-btn" id="btn-sync-clash-adv" ${ui.syncingClash ? "disabled" : ""}>立即同步测试</button>
        </div>
      </section>
    `;
  } else if (ui.tab === "subs") {
    body = renderSubscriptions(snap.clash.local_profiles, snap.swapping, esc);
  } else {
    const gUpd = ui.guardUpdateResult;
    const aUpd = ui.azUpdateResult;
    body = `
      <section class="card" id="sec-version-update">
        <div class="card-head">
          <span class="card-title">版本与更新</span>
          <button class="small-btn ghost" id="btn-check-both-card" ${ui.checkingGuardUpdate || ui.checkingAzUpdate || ui.updatingGuard ? "disabled" : ""}>${ui.checkingGuardUpdate || ui.checkingAzUpdate ? "检查中..." : "检查全部"}</button>
        </div>
        <div class="upd-row">
          <div class="upd-info">
            <div class="upd-top">
              <b>AzureIP Guard</b>
              <span class="chip">v${esc(snap.app_version)}</span>
            </div>
            ${
              ui.checkingGuardUpdate || gUpd
                ? `<small class="upd-status ${gUpd?.update_available ? "accent" : ""}">${esc(ui.checkingGuardUpdate ? "正在检查 GitHub Releases..." : gUpd!.message)}</small>`
                : ""
            }
          </div>
          <div class="upd-acts">
            ${
              gUpd && gUpd.update_available
                ? gUpd.can_auto_update
                  ? `<button class="small-btn primary-sm" id="btn-open-guard-modal" ${ui.updatingGuard ? "disabled" : ""}>更新</button>`
                  : `<button class="small-btn ghost" id="btn-open-guard-release">下载</button>`
                : ""
            }
            <button class="small-btn" id="btn-check-guard-update" ${ui.checkingGuardUpdate || ui.updatingGuard ? "disabled" : ""}>${ui.checkingGuardUpdate ? "..." : "检查"}</button>
          </div>
        </div>
        <div class="upd-row">
          <div class="upd-info">
            <div class="upd-top">
              <b>Azure CLI</b>
              <span class="chip ${snap.az_cli.installed ? "" : "dim"}">${snap.az_cli.installed ? `v${esc(snap.az_cli.version)}` : "未安装"}</span>
            </div>
            ${
              ui.checkingAzUpdate || aUpd
                ? `<small class="upd-status ${aUpd?.update_available ? "accent" : ""}">${esc(ui.checkingAzUpdate ? "正在检查 Azure CLI Releases..." : aUpd!.message)}</small>`
                : ""
            }
          </div>
          <div class="upd-acts">
            ${
              aUpd && aUpd.update_available
                ? `<button class="small-btn primary-sm" id="btn-upgrade-az-cli" ${snap.installing_az ? "disabled" : ""}>${snap.installing_az ? "安装中" : "升级"}</button>`
                : ""
            }
            <button class="small-btn" id="btn-check-az-update" ${ui.checkingAzUpdate || snap.installing_az ? "disabled" : ""}>${ui.checkingAzUpdate ? "..." : "检查"}</button>
          </div>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">关于</span>
          <span class="chip dim">MIT</span>
        </div>
        <div class="btn-row" style="margin-top:0">
          <button class="small-btn ghost about-btn" id="btn-about-author">作者首页 zakee.fun</button>
          <button class="small-btn ghost about-btn" id="btn-about-repo">开源首页</button>
        </div>
        <div class="btn-row">
          <button class="small-btn about-btn" id="btn-about-afdian">爱发电</button>
          <button class="small-btn ghost about-btn heart-btn" id="btn-thank-ms">感谢微软</button>
        </div>
      </section>

      <section class="card">
        <div class="card-head">
          <span class="card-title">IP 更换历史（${Math.min(ui.history.length, 10)}/10）</span>
          ${
            ui.history.length > 0
              ? `<button class="small-btn danger-outline" id="btn-clear-history">清空</button>`
              : ""
          }
        </div>
        ${
          ui.history.length === 0
            ? `<div class="empty-state">暂无 IP 更换记录</div>`
            : ui.history
                .slice(0, 10)
                .map(
                  (h) => `
              <div class="hist-item">
                <div class="hist-top">
                  <span class="hist-ip">${esc(h.old_ip || "无")} → ${esc(h.new_ip || "失败")}</span>
                  <span class="chip ${h.success ? "good" : "bad"}">${h.trigger === "watchdog" ? "断网守护" : h.trigger === "schedule" ? "定时轮换" : "手动"}·${h.success ? "成功" : "失败"}</span>
                </div>
                <div class="hist-sub">${esc(h.timestamp)} · ${h.old_pip_deleted ? "旧IP已释放" : "旧IP未释放"}${h.clash_synced ? " · Clash已热重载" : ""}${h.verify_latency_ms != null ? ` · 复测 ${h.verify_latency_ms}ms` : ""}</div>
                ${!h.success ? `<div class="hist-sub" style="color:var(--bad-fg)">${esc(h.message)}</div>` : ""}
              </div>
            `
                )
                .join("")
        }
      </section>
    `;
  }

  return `
    <div class="adv-view">
      <div class="adv-topbar">
        <button class="back-btn" id="btn-back-home">← 返回</button>
        <span class="adv-title">模块与配置</span>
        <button class="link-btn" id="btn-open-logs">日志</button>
      </div>
      <div class="adv-tabs">
        ${tabs
          .map(
            (t) =>
              `<button class="adv-tab ${ui.tab === t.id ? "active" : ""}" data-tab="${t.id}">${t.label}</button>`
          )
          .join("")}
      </div>
      <div class="adv-scroll">${body}</div>
      <footer class="app-footer">
        <div class="footer-left">
          <span class="notice-text ${ui.notice ? "show" : ""}" id="notice-el">${esc(ui.notice)}</span>
        </div>
        <div class="footer-right">
          <button class="ver-stack ver-btn" id="btn-ver-about" title="查看版本与更新">
            <span class="ver-line bridge">guard:v${esc(snap.app_version)}</span>
            <span class="ver-line core">${snap.az_cli.installed ? `az:v${esc(snap.az_cli.version)}` : "az:未安装"}</span>
          </button>
          <button class="icon-btn" id="btn-check-all-updates" title="检查 Guard 与 Azure CLI 更新" ${ui.checkingGuardUpdate || ui.checkingAzUpdate || ui.updatingGuard ? "disabled" : ""}>
            <svg class="${ui.checkingGuardUpdate || ui.checkingAzUpdate ? "spin" : ""}" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M21 12a9 9 0 1 1-2.64-6.36"></path>
              <polyline points="21 3 21 9 15 9"></polyline>
            </svg>
          </button>
        </div>
      </footer>
    </div>
  `;
}

function renderModals(snap: DashboardSnapshot): string {
  let html = "";

  if (ui.showLogs) {
    html += `
      <div class="modal-mask" id="logs-mask">
        <div class="modal-box log-modal">
          <div class="modal-head">
            <b>运行日志（最近 ${ui.logs.length} 条）</b>
            <div class="modal-actions">
              <button class="small-btn ghost" id="btn-copy-logs">复制</button>
              <button class="small-btn ghost" id="btn-clear-logs">清空</button>
              <button class="small-btn" id="btn-close-logs">关闭</button>
            </div>
          </div>
          <pre class="log-pre">${esc(ui.logs.join("\n") || "暂无日志")}</pre>
        </div>
      </div>
    `;
  }

  if (ui.deviceCode) {
    html += `
      <div class="modal-mask">
        <div class="modal-box">
          <div class="modal-head">
            <b>Azure 设备码授权</b>
            <button class="small-btn danger-outline" id="btn-cancel-device-login">取消</button>
          </div>
          <div class="modal-body">
            <p class="modal-desc">请点击下方按钮复制设备码并打开微软验证页（<code>${esc(ui.deviceCode.url)}</code>），粘贴代码并选择目标 Azure 账号登录：</p>
            <div class="device-code-box">${esc(ui.deviceCode.code)}</div>
            <button class="save-btn" id="btn-copy-open-device">复制设备码并打开登录页</button>
          </div>
        </div>
      </div>
    `;
  }

  if (ui.showSwapConfirm) {
    const t = snap.config.azure_target;
    const strat = snap.config.swap_strategy === "create_first" ? "先建后删" : "先删后建（立刻释放旧 IP）";
    html += `
      <div class="modal-mask" id="confirm-mask">
        <div class="modal-box">
          <div class="modal-head">
            <b>确认更换 Azure 公网 IP</b>
            <button class="small-btn ghost" id="btn-cancel-swap">取消</button>
          </div>
          <div class="modal-body">
            <p class="modal-desc">
              目标：<b>${esc(t.vm_name)}</b>（当前 IP：<code>${esc(t.last_known_ip || snap.clash.node_current_ip || "未知")}</code>）<br/>
              策略：<b>${strat}</b><br/>
              换完后将自动更新 Clash 节点 <b>${esc(snap.config.clash.node_name)}</b> 并热重载，随后复测 Google 204。
            </p>
            <div class="btn-row">
              <button class="small-btn ghost" id="btn-cancel-swap-2">取消</button>
              <button class="small-btn primary-sm" id="btn-confirm-swap">立即执行更换</button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  if (ui.showGuardUpdateModal && ui.guardUpdateResult) {
    const u = ui.guardUpdateResult;
    html += `
      <div class="modal-mask" id="guard-update-mask">
        <div class="modal-box">
          <div class="modal-head">
            <b>发现 AzureIP Guard 新版本</b>
            <button class="small-btn ghost" id="btn-close-guard-modal" ${ui.updatingGuard ? "disabled" : ""}>取消</button>
          </div>
          <div class="modal-body">
            <div class="update-modal-ver">
              <span class="chip dim">当前 v${esc(u.current_version)}</span>
              <span class="arrow">→</span>
              <span class="chip">最新 v${esc(u.latest_version)}</span>
            </div>
            <p class="modal-desc">
              ${
                u.can_auto_update
                  ? "点击立即更新后，程序将自动下载新版程序并核验 SHA256 完整性，随后覆盖当前可执行文件并自动重启。"
                  : "当前发布未附带直链程序，请前往 GitHub Release 页面手动下载。"
              }
            </p>
            ${
              u.release_notes
                ? `<pre class="release-notes">${esc(u.release_notes)}</pre>`
                : ""
            }
            ${
              u.can_auto_update
                ? `<button class="save-btn" id="btn-confirm-guard-update" ${ui.updatingGuard ? "disabled" : ""}>${ui.updatingGuard ? "正在下载并校验更新..." : "立即下载并覆盖重启"}</button>`
                : ""
            }
            <div class="btn-row">
              ${
                u.release_url
                  ? `<button class="small-btn ghost" id="btn-modal-guard-release" ${ui.updatingGuard ? "disabled" : ""}>打开 Release 页</button>`
                  : ""
              }
              <button class="small-btn ghost" id="btn-later-guard-modal" ${ui.updatingGuard ? "disabled" : ""}>稍后再说</button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  return html;
}

function spawnThankHeart(btn: HTMLElement) {
  const rect = btn.getBoundingClientRect();
  const colors = ["#ff5c77", "#ff758f", "#ef476f", "#ff85a1", "#e63946"];
  const heart = document.createElement("span");
  heart.className = "floating-heart";
  heart.textContent = "❤";
  const jitterX = (Math.random() - 0.5) * Math.min(rect.width * 0.7, 70);
  const dx = (Math.random() - 0.5) * 44;
  const rot = (Math.random() - 0.5) * 32;
  const size = 14 + Math.random() * 6;
  heart.style.left = `${rect.left + rect.width / 2 + jitterX}px`;
  heart.style.top = `${rect.top + 4}px`;
  heart.style.fontSize = `${size.toFixed(1)}px`;
  heart.style.color = colors[Math.floor(Math.random() * colors.length)];
  heart.style.setProperty("--dx", `${dx.toFixed(1)}px`);
  heart.style.setProperty("--rot", `${rot.toFixed(1)}deg`);
  document.body.appendChild(heart);
  window.setTimeout(() => heart.remove(), 1100);
}

function bindEvents() {
  const on = (id: string, fn: () => void) => {
    document.getElementById(id)?.addEventListener("click", fn);
  };
  if (ui.view === "settings" && ui.tab === "subs") {
    bindSubscriptions(render, showNotice, copyText);
  }

  // Common
  on("btn-open-logs", () => void openLogsModal());
  on("btn-close-logs", () => {
    ui.showLogs = false;
    render();
  });
  on("btn-copy-logs", () => void copyText(ui.logs.join("\n"), "运行日志"));
  on("btn-clear-logs", async () => {
    await invoke("clear_logs");
    ui.logs = [];
    render();
  });
  document.getElementById("logs-mask")?.addEventListener("click", (e) => {
    if ((e.target as HTMLElement).id === "logs-mask") {
      ui.showLogs = false;
      render();
    }
  });

  // Device code modal
  on("btn-copy-open-device", async () => {
    if (!ui.deviceCode) return;
    await copyText(ui.deviceCode.code, "设备码");
    await invoke("open_external_url", { url: ui.deviceCode.url });
  });
  on("btn-cancel-device-login", () => void doCancelAzLogin());
  on("btn-az-cancel-login", () => void doCancelAzLogin());

  // Confirm swap modal
  on("btn-cancel-swap", () => {
    ui.showSwapConfirm = false;
    render();
  });
  on("btn-cancel-swap-2", () => {
    ui.showSwapConfirm = false;
    render();
  });
  on("btn-confirm-swap", () => void doManualSwap());

  // Guard update modal
  on("btn-close-guard-modal", () => {
    if (!ui.updatingGuard) {
      ui.showGuardUpdateModal = false;
      render();
    }
  });
  on("btn-later-guard-modal", () => {
    if (!ui.updatingGuard) {
      ui.showGuardUpdateModal = false;
      render();
    }
  });
  on("btn-confirm-guard-update", () => void doRunGuardUpdate());
  on("btn-modal-guard-release", () => {
    if (ui.guardUpdateResult?.release_url) {
      void invoke("open_external_url", { url: ui.guardUpdateResult.release_url });
    }
  });
  on("btn-open-guard-modal", () => {
    ui.showGuardUpdateModal = true;
    render();
  });
  on("btn-open-guard-release", () => {
    if (ui.guardUpdateResult?.release_url) {
      void invoke("open_external_url", { url: ui.guardUpdateResult.release_url });
    }
  });
  on("btn-check-all-updates", () => void doCheckAllUpdates());
  on("btn-check-both-card", () => void doCheckAllUpdates());
  on("btn-check-guard-update", () => void doCheckGuardUpdate(true));
  on("btn-check-az-update", () => void doCheckAzUpdate());
  on("btn-upgrade-az-cli", () => void doInstallAzCli());

  // Home events
  on("btn-create-shortcut", () => void doCreateShortcut());
  on("btn-probe-top", () => void doProbe());
  on("btn-probe", () => void doProbe());
  on("btn-swap-now", () => {
    ui.showSwapConfirm = true;
    render();
  });
  on("btn-sync-clash", () => void doSyncClash());
  on("btn-copy-ip", () => {
    const ip = ui.snap?.config.azure_target.last_known_ip || ui.snap?.clash.node_current_ip || "";
    void copyText(ip, "公网 IP");
  });
  on("btn-refresh-ip", () => void doRefreshTargetIp());
  on("btn-refresh-all", () => void doRefreshAll());
  on("btn-autostart", () => void doToggleAutostart());
  on("btn-reset-circuit", () => void doResetCircuit());
  on("btn-reset-circuit-adv", () => void doResetCircuit());

  const jumpToSettings = (tab: SettingsTab, scrollTarget = "") => {
    ui.view = "settings";
    ui.tab = tab;
    ui.pendingScrollTarget = scrollTarget;
    if (ui.snap) ui.draft = JSON.parse(JSON.stringify(ui.snap.config));
    render();
  };

  on("btn-open-az", () => jumpToSettings("cli"));
  on("btn-ver-about", async () => {
    await refreshHistory();
    jumpToSettings("history", "sec-version-update");
  });
  on("btn-open-billing", () => jumpToSettings("billing"));
  on("btn-jump-target", () => jumpToSettings("cli", "sec-vm-bind"));
  on("guide-az", () => jumpToSettings("cli", ui.snap?.az_cli.installed ? "sec-az-auth" : ""));
  on("guide-vm", () => jumpToSettings("cli", "sec-vm-bind"));
  on("guide-wd", () => jumpToSettings("watchdog"));
  on("guide-clash", () => jumpToSettings("clash"));
  document.getElementById("btn-card-refresh-billing")?.addEventListener("click", (e) => {
    e.stopPropagation();
    void doRefreshBilling();
  });
  on("btn-open-settings", () => {
    ui.view = "settings";
    if (ui.snap) ui.draft = JSON.parse(JSON.stringify(ui.snap.config));
    render();
  });
  on("btn-back-home", () => {
    ui.view = "home";
    render();
  });

  document.querySelectorAll<HTMLButtonElement>("[data-wd]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const m = Number(btn.dataset.wd || "0");
      void doSetWatchdog(m);
    });
  });
  document.querySelectorAll<HTMLButtonElement>("[data-rot]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const h = Number(btn.dataset.rot || "0");
      void doSetAutoRotate(h);
    });
  });
  document.querySelectorAll<HTMLButtonElement>("[data-bh]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const h = Number(btn.dataset.bh || "4");
      void doSetBillingInterval(h);
    });
  });

  // Settings tab switching
  document.querySelectorAll<HTMLButtonElement>("[data-tab]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      syncDraftFromDom();
      ui.tab = btn.dataset.tab as SettingsTab;
      if (ui.tab === "history") {
        await refreshHistory();
      }
      render();
      if (ui.tab === "subs") void refreshSubscriptions(render);
    });
  });

  // Settings actions
  on("btn-install-az", () => void doInstallAzCli());
  on("btn-detect-az", () => void doRefreshAll());
  on("btn-az-login-browser", () => void doAzLoginBrowser());
  on("btn-az-login-device", () => void doAzLoginDeviceCode());
  on("btn-az-logout", () => void doAzLogout());
  on("btn-load-subs", () => void doLoadSubscriptions());
  on("btn-inject-probe", () => void doInjectNodeProbePort());
  on("btn-test-proxy-port", () => void doTestProxyPort());
  on("btn-inject-direct", () => void doInjectDirectPort());
  on("btn-test-direct", () => void doTestDirectProxy());
  on("btn-match-clash-node", () => void doMatchClashNode());
  on("btn-save-settings", () => void saveCurrentSettings());
  on("btn-scan-vms", () => void doScanVms());
  on("btn-refresh-vm-net", () => void doRefreshTargetIp());
  on("btn-scan-orphans", () => void doScanOrphans());
  on("btn-refresh-billing", () => void doRefreshBilling());
  on("btn-open-sponsorship", () =>
    void invoke("open_external_url", { url: "https://www.microsoftazuresponsorships.com/balance" })
  );
  on("btn-open-eduhub", () =>
    void invoke("open_external_url", {
      url: "https://portal.azure.com/#view/Microsoft_Azure_Education/EducationMenuBlade/~/overview",
    })
  );
  on("btn-sync-clash-adv", async () => {
    await saveCurrentSettings("已保存 Clash 设置，正在同步...");
    await doSyncClash();
  });
  on("btn-open-clash-dir", () => void invoke("open_dir", { kind: "clash" }));
  on("btn-about-author", () => void invoke("open_external_url", { url: "https://zakee.fun" }));
  on("btn-about-repo", () =>
    void invoke("open_external_url", { url: "https://github.com/zakee039/azureip" })
  );
  on("btn-about-afdian", () =>
    void invoke("open_external_url", { url: "https://ifdian.net/a/zakee/plan" })
  );
  document.getElementById("btn-thank-ms")?.addEventListener("click", (e) => {
    spawnThankHeart(e.currentTarget as HTMLElement);
  });
  on("btn-clear-history", async () => {
    await invoke("clear_history");
    ui.history = [];
    showNotice("已清空更换历史");
    render();
  });

  document.querySelectorAll<HTMLButtonElement>("[data-sub-id]").forEach((btn) => {
    btn.addEventListener("click", () => {
      void doSelectSubscription(btn.dataset.subId || "");
    });
  });
  document.querySelectorAll<HTMLButtonElement>("[data-vm-name]").forEach((btn) => {
    btn.addEventListener("click", () => {
      void doBindVm(btn.dataset.vmRg || "", btn.dataset.vmName || "");
    });
  });
  document.querySelectorAll<HTMLButtonElement>("[data-orphan-name]").forEach((btn) => {
    btn.addEventListener("click", () => {
      void doDeleteOrphan(btn.dataset.orphanRg || "", btn.dataset.orphanName || "");
    });
  });

  document.querySelectorAll<HTMLElement>("[data-strategy]").forEach((el) => {
    el.addEventListener("click", () => {
      if (!ui.draft) return;
      ui.draft.swap_strategy = el.dataset.strategy || "delete_first";
      render();
    });
  });

  document.querySelectorAll<HTMLElement>("[data-pmode]").forEach((el) => {
    el.addEventListener("click", () => {
      syncDraftFromDom();
      if (!ui.draft) return;
      ui.draft.probe_mode = el.dataset.pmode || "clash_node";
      render();
    });
  });

  const selNode = document.getElementById("sel-clash-node") as HTMLSelectElement | null;
  if (selNode) {
    selNode.addEventListener("change", () => {
      const inp = document.getElementById("inp-clash-node") as HTMLInputElement | null;
      if (inp) inp.value = selNode.value;
      if (ui.draft) ui.draft.clash.node_name = selNode.value;
    });
  }
}

let lastRenderedView: "home" | "settings" | null = null;
let lastRenderedTab: SettingsTab | null = null;

function render() {
  const root = document.getElementById("app");
  if (!root) return;
  if (!ui.snap || !ui.draft) {
    root.innerHTML = `<div class="empty-state" style="margin-top:260px">正在加载 AzureIP Guard ...</div>`;
    return;
  }

  const samePage = lastRenderedView === ui.view && lastRenderedTab === ui.tab;
  if (samePage && ui.view === "settings") {
    syncDraftFromDom();
  }
  const prevScrollEl = document.querySelector(".adv-scroll") as HTMLElement | null;
  const savedAdvScroll = samePage && prevScrollEl ? prevScrollEl.scrollTop : 0;
  const prevLogEl = document.querySelector(".log-pre") as HTMLElement | null;
  const savedLogScroll = prevLogEl ? prevLogEl.scrollTop : null;

  const activeEl = document.activeElement as HTMLElement | null;
  const activeTag = activeEl?.tagName ?? "";
  const preserveInputFocus =
    samePage &&
    activeEl &&
    activeEl.id &&
    (activeTag === "INPUT" || activeTag === "SELECT" || activeTag === "TEXTAREA");
  const activeId = preserveInputFocus ? activeEl!.id : "";
  const selStart =
    preserveInputFocus && activeEl instanceof HTMLInputElement ? activeEl.selectionStart : null;
  const selEnd =
    preserveInputFocus && activeEl instanceof HTMLInputElement ? activeEl.selectionEnd : null;

  root.innerHTML =
    (ui.view === "home" ? renderHome(ui.snap) : renderSettings(ui.snap, ui.draft)) +
    renderModals(ui.snap);
  lastRenderedView = ui.view;
  lastRenderedTab = ui.tab;

  bindEvents();

  if (ui.pendingScrollTarget) {
    const targetId = ui.pendingScrollTarget;
    ui.pendingScrollTarget = "";
    window.requestAnimationFrame(() => {
      const targetEl = document.getElementById(targetId);
      if (targetEl) targetEl.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  } else if (samePage && savedAdvScroll > 0) {
    const nextScrollEl = document.querySelector(".adv-scroll") as HTMLElement | null;
    if (nextScrollEl) {
      nextScrollEl.scrollTop = savedAdvScroll;
      window.requestAnimationFrame(() => {
        const el = document.querySelector(".adv-scroll") as HTMLElement | null;
        if (el) el.scrollTop = savedAdvScroll;
      });
    }
  }
  if (savedLogScroll !== null) {
    const nextLogEl = document.querySelector(".log-pre") as HTMLElement | null;
    if (nextLogEl) nextLogEl.scrollTop = savedLogScroll;
  }
  if (activeId) {
    const el = document.getElementById(activeId) as HTMLElement | null;
    if (el) {
      el.focus({ preventScroll: true });
      if (el instanceof HTMLInputElement && selStart !== null && selEnd !== null) {
        try {
          el.setSelectionRange(selStart, selEnd);
        } catch {
          // ignore for non-text input types like number
        }
      }
    }
  }
}

async function bootstrap() {
  render();
  await refreshDashboard(false, true);

  await listen("state-updated", () => {
    void refreshDashboard(false, false);
    if (ui.showLogs) {
      void invoke<string[]>("get_logs").then((logs) => {
        ui.logs = logs;
        const pre = document.querySelector(".log-pre");
        if (pre) {
          pre.textContent = logs.join("\n") || "暂无日志";
          pre.scrollTop = pre.scrollHeight;
        }
      });
    }
  });

  await listen("subscriptions-updated", () => {
    if (ui.view === "settings" && ui.tab === "subs") void refreshSubscriptions(render);
  });

  await listen<DeviceCodeNotice>("az-device-code", (ev) => {
    ui.deviceCode = ev.payload;
    render();
  });

  await listen<string>("az-mfa-tenant", (ev) => {
    const tid = String(ev.payload || "").trim();
    if (tid) {
      if (ui.draft) ui.draft.azure_tenant = tid;
      const inp = document.getElementById("inp-az-tenant") as HTMLInputElement | null;
      if (inp) inp.value = tid;
      showNotice(`检测到租户要求 MFA 双重验证，已自动填入租户 ID (${tid}) 并重新发起验证...`);
      render();
    }
  });

  // Live 1s countdown ticker for watchdog chip
  window.setInterval(() => {
    if (ui.countdownSec > 0) {
      ui.countdownSec -= 1;
      const chip = document.getElementById("wd-chip");
      const wd = ui.snap?.watchdog;
      if (chip && wd) {
        if (wd.state === "running") chip.textContent = `守护中 · ${fmtSec(ui.countdownSec)}`;
        else if (wd.state === "cooldown") chip.textContent = `冷却中 · ${fmtSec(ui.countdownSec)}`;
        else if (wd.state === "campus_offline") chip.textContent = `直连离线 · ${fmtSec(ui.countdownSec)}`;
      }
    }
  }, 1000);
}

void bootstrap();
