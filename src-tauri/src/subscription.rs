use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Mutex,
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

use crate::{clash, config, push_log, AppState};

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub struct SubscriptionStore(Mutex<()>);

#[derive(Serialize, Deserialize)]
struct Settings {
    worker_url: String,
    admin_token: String,
    auto_push: bool,
    groups: Vec<Group>,
}

#[derive(Serialize, Deserialize)]
struct Group {
    id: String,
    name: String,
    template: Option<Template>,
    selected: Vec<String>,
    token: String,
    token_confirmed: bool,
    uploaded_to: String,
    last_push: Option<PushStatus>,
}

#[derive(Serialize, Deserialize)]
struct Template {
    file: String,
    source_name: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct PushStatus {
    at: String,
    ok: bool,
    message: String,
}

#[derive(Serialize)]
struct GroupView {
    id: String,
    name: String,
    source_name: Option<String>,
    nodes: Vec<clash::ClashNodeInfo>,
    selected: Vec<String>,
    has_link: bool,
    last_push: Option<PushStatus>,
}

#[derive(Serialize)]
pub struct SubscriptionView {
    worker_url: String,
    has_admin_token: bool,
    auto_push: bool,
    groups: Vec<GroupView>,
    link: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SubscriptionAction {
    Get,
    Save {
        worker_url: String,
        admin_token: String,
        auto_push: bool,
    },
    Test {
        worker_url: String,
        admin_token: String,
    },
    Add,
    Edit {
        id: String,
        name: String,
        selected: Vec<String>,
    },
    Import {
        id: String,
        clash_file: Option<String>,
    },
    Push {
        id: String,
        reset: bool,
    },
    Copy {
        id: String,
    },
    Delete {
        id: String,
    },
}

fn random_token<const N: usize>() -> Result<String, String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "生成随机 Token 失败")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Group {
    fn new(name: &str) -> Result<Self, String> {
        Ok(Self {
            id: random_token::<16>()?,
            name: name.into(),
            template: None,
            selected: Vec::new(),
            token: String::new(),
            token_confirmed: false,
            uploaded_to: String::new(),
            last_push: None,
        })
    }

    fn has_link(&self, worker_url: &str) -> bool {
        self.token_confirmed && self.uploaded_to == worker_url
    }

    fn nodes(&self, dir: &Path) -> Result<Vec<clash::ClashNodeInfo>, String> {
        let Some(template) = &self.template else {
            return Ok(Vec::new());
        };
        Ok(
            clash::subscription_yaml_nodes(&read_yaml(&dir.join(&template.file))?)?
                .into_iter()
                .filter(|(name, server)| !name.is_empty() && !server.is_empty())
                .map(|(name, server)| clash::ClashNodeInfo { name, server })
                .collect(),
        )
    }
}

impl Settings {
    fn load(dir: &Path) -> Result<Self, String> {
        match fs::read(dir.join("settings.dat")) {
            Ok(data) => serde_json::from_slice(&protect(data, false)?)
                .map_err(|_| "订阅设置格式无效".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let settings = Self {
                    worker_url: String::new(),
                    admin_token: String::new(),
                    auto_push: false,
                    groups: vec![Group::new("本机 Clash")?, Group::new("iPhone Stash")?],
                };
                settings.save(dir)?;
                Ok(settings)
            }
            Err(e) => Err(format!("读取订阅设置失败：{e}")),
        }
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("创建订阅目录失败：{e}"))?;
        let data = serde_json::to_vec(self).map_err(|_| "序列化订阅设置失败")?;
        let encrypted = protect(data, true)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)
            .map_err(|e| format!("创建订阅设置临时文件失败：{e}"))?;
        file.write_all(&encrypted)
            .map_err(|e| format!("保存订阅设置失败：{e}"))?;
        file.persist(dir.join("settings.dat"))
            .map_err(|e| format!("保存订阅设置失败：{}", e.error))?;
        Ok(())
    }

    fn group_index(&self, id: &str) -> Result<usize, String> {
        self.groups
            .iter()
            .position(|group| group.id == id)
            .ok_or_else(|| "订阅分组不存在".into())
    }

    fn view(&self, dir: &Path, link: Option<String>) -> SubscriptionView {
        SubscriptionView {
            worker_url: self.worker_url.clone(),
            has_admin_token: !self.admin_token.is_empty(),
            auto_push: self.auto_push,
            groups: self
                .groups
                .iter()
                .map(|group| GroupView {
                    id: group.id.clone(),
                    name: group.name.clone(),
                    source_name: group
                        .template
                        .as_ref()
                        .map(|template| template.source_name.clone()),
                    nodes: group.nodes(dir).unwrap_or_default(),
                    selected: group.selected.clone(),
                    has_link: group.has_link(&self.worker_url),
                    last_push: group.last_push.clone(),
                })
                .collect(),
            link,
        }
    }
}

// DPAPI binds the locally saved admin and subscription tokens to the Windows user.
fn protect(mut input: Vec<u8>, encrypt: bool) -> Result<Vec<u8>, String> {
    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI owns the returned allocation until LocalFree. The input stays alive for the call.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &data,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(if encrypt {
                "无法保护订阅凭据"
            } else {
                "无法读取当前 Windows 用户的订阅凭据"
            }
            .into());
        }
        let result = if out.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec()
        };
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

fn read_yaml(path: &Path) -> Result<String, String> {
    let mut contents = Vec::new();
    File::open(path)
        .and_then(|file| {
            file.take((MAX_BODY_BYTES + 1) as u64)
                .read_to_end(&mut contents)
        })
        .map_err(|e| format!("读取 YAML 失败：{e}"))?;
    if contents.len() > MAX_BODY_BYTES {
        return Err("YAML 超过 2 MiB".into());
    }
    String::from_utf8(contents).map_err(|_| "YAML 必须使用 UTF-8 编码".into())
}

fn import_template(
    dir: &Path,
    settings: &mut Settings,
    index: usize,
    path: &Path,
    ip: &str,
) -> Result<(), String> {
    let contents = read_yaml(path)?;
    let nodes = clash::subscription_yaml_nodes(&contents)?;
    if !nodes
        .iter()
        .any(|(name, server)| !name.is_empty() && !server.is_empty())
    {
        return Err("YAML 中没有带 server 的代理节点".into());
    }
    let group = &mut settings.groups[index];
    let mut selected: Vec<_> = nodes
        .iter()
        .filter(|(name, server)| !server.is_empty() && group.selected.contains(name))
        .map(|(name, _)| name.clone())
        .collect();
    if selected.is_empty() && !ip.is_empty() {
        selected.extend(
            nodes
                .into_iter()
                .filter(|(name, server)| !name.is_empty() && server == ip)
                .map(|(name, _)| name),
        );
    }
    let file = format!("{}.yaml", random_token::<16>()?);
    fs::write(dir.join(&file), contents).map_err(|e| format!("保存 YAML 副本失败：{e}"))?;
    let old = group.template.replace(Template {
        file: file.clone(),
        source_name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    });
    group.selected = selected;
    if let Err(e) = settings.save(dir) {
        let _ = fs::remove_file(dir.join(file));
        return Err(e);
    }
    if let Some(old) = old {
        let _ = fs::remove_file(dir.join(old.file));
    }
    Ok(())
}

fn worker_origin(raw: &str) -> Result<String, String> {
    let url = url::Url::parse(raw.trim()).map_err(|_| "Worker 地址无效")?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Worker 地址须为 HTTPS 主机地址".into());
    }
    Ok(url.origin().ascii_serialization())
}

fn check_token(token: &str) -> Result<(), String> {
    if (16..=256).contains(&token.len()) && token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Ok(());
    }
    Err("请填写有效的 Admin Token".into())
}

fn worker_request(
    method: &str,
    origin: &str,
    path: &str,
    token: &str,
    proxy: &str,
    body: Option<&str>,
) -> Result<Value, String> {
    check_token(token)?;
    let build_agent = || {
        ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
    };
    let direct = build_agent().build();
    let proxied = ureq::Proxy::new(proxy)
        .ok()
        .map(|proxy| build_agent().proxy(proxy).build());
    let mut agent = proxied.as_ref().unwrap_or(&direct);
    let url = format!("{origin}{path}");
    let send = |agent: &ureq::Agent| {
        let request = agent
            .request(method, &url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/json");
        match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(body),
            None => request.call(),
        }
    };
    let mut response = send(agent);
    if proxied.is_some() && matches!(response, Err(ureq::Error::Transport(_))) {
        agent = &direct;
        response = send(agent);
    }
    if matches!(response, Err(ureq::Error::Status(429, _))) && method == "PUT" {
        thread::sleep(Duration::from_millis(1100));
        response = send(agent);
    }
    let response = match response {
        Ok(response) if response.status() == 200 => response,
        Ok(response) => return Err(format!("Worker 返回 HTTP {}", response.status())),
        Err(ureq::Error::Status(401, _)) => return Err("Worker 拒绝了 Admin Token".into()),
        Err(ureq::Error::Status(status, _)) => return Err(format!("Worker 返回 HTTP {status}")),
        Err(ureq::Error::Transport(_)) => return Err("无法连接 Worker".into()),
    };
    let value: Value = serde_json::from_reader(response.into_reader().take(4096))
        .map_err(|_| "Worker 响应格式无效")?;
    if value["ok"] != true {
        return Err("Worker 操作未成功".into());
    }
    Ok(value)
}

fn publish(
    dir: &Path,
    settings: &mut Settings,
    index: usize,
    ip: &str,
    proxy: &str,
    reset: bool,
) -> Result<(), String> {
    let result = send_yaml(dir, settings, index, ip, proxy, reset);
    settings.groups[index].last_push = Some(PushStatus {
        at: Local::now().format("%m-%d %H:%M:%S").to_string(),
        ok: result.is_ok(),
        message: result
            .as_ref()
            .err()
            .cloned()
            .unwrap_or_else(|| format!("已推送 {ip}")),
    });
    settings.save(dir)?;
    result
}

fn send_yaml(
    dir: &Path,
    settings: &mut Settings,
    index: usize,
    ip: &str,
    proxy: &str,
    reset: bool,
) -> Result<(), String> {
    check_token(&settings.admin_token)?;
    if !clash::is_valid_public_ipv4(ip) {
        return Err("请先获取目标 VM 的公网 IPv4".into());
    }
    let group = &mut settings.groups[index];
    let template = group.template.as_ref().ok_or("请先绑定 YAML")?;
    if group.selected.is_empty() {
        return Err("请至少勾选一个更新节点".into());
    }
    let original = read_yaml(&dir.join(&template.file))?;
    let content = clash::replace_selected_servers_in_yaml(&original, &group.selected, ip.trim())?;
    if group.token.is_empty() || (reset && group.token_confirmed) {
        group.token = random_token::<32>()?;
        group.token_confirmed = false;
    }
    let body = json!({ "content": content, "name": group.name, "token": group.token }).to_string();
    if body.len() > MAX_BODY_BYTES {
        return Err("上传内容超过 2 MiB".into());
    }
    if group.uploaded_to != settings.worker_url {
        group.uploaded_to.clone_from(&settings.worker_url);
        group.token_confirmed = false;
    }
    let id = group.id.clone();
    // Save the pending token first so a lost response can be retried with the same token.
    settings.save(dir)?;
    let response = worker_request(
        "PUT",
        &settings.worker_url,
        &format!("/api/sub/{id}"),
        &settings.admin_token,
        proxy,
        Some(&body),
    )?;
    if response["group_id"] != id || response["encrypted"] != true {
        return Err("Worker 未确认加密写入".into());
    }
    settings.groups[index].token_confirmed = true;
    Ok(())
}

fn subscription_dir() -> PathBuf {
    config::app_data_dir().join("subscriptions")
}

fn current_target(app: &AppHandle) -> Result<(String, String, PathBuf), String> {
    let state = app.state::<AppState>();
    let current = state.inner.lock().map_err(|_| "状态锁异常")?;
    let config = &current.config;
    let ip = if config.azure_target.is_configured() {
        config.azure_target.last_known_ip.clone()
    } else {
        String::new()
    };
    Ok((
        ip,
        config.azure_direct_proxy.clone(),
        PathBuf::from(&config.clash.verge_dir),
    ))
}

#[tauri::command]
pub async fn manage_subscriptions(
    app: AppHandle,
    action: SubscriptionAction,
) -> Result<SubscriptionView, String> {
    tauri::async_runtime::spawn_blocking(move || manage(&app, action))
        .await
        .map_err(|_| "订阅任务异常")?
}

fn manage(app: &AppHandle, action: SubscriptionAction) -> Result<SubscriptionView, String> {
    let picked = if let SubscriptionAction::Import {
        clash_file: None, ..
    } = &action
    {
        rfd::FileDialog::new()
            .add_filter("YAML", &["yaml", "yml"])
            .pick_file()
    } else {
        None
    };
    let store = app.state::<SubscriptionStore>();
    let _lock = store.0.lock().map_err(|_| "订阅状态锁异常")?;
    let dir = subscription_dir();
    let mut settings = Settings::load(&dir)?;
    let (ip, proxy, clash_dir) = current_target(app)?;
    let mut link = None;

    match action {
        SubscriptionAction::Get => {}
        SubscriptionAction::Save {
            worker_url,
            admin_token,
            auto_push,
        } => {
            let origin = worker_origin(&worker_url)?;
            let token = admin_token.trim();
            if !token.is_empty() {
                check_token(token)?;
                settings.admin_token = token.into();
            } else if origin != settings.worker_url {
                settings.admin_token.clear();
            }
            if auto_push {
                check_token(&settings.admin_token)?;
            }
            settings.worker_url = origin;
            settings.auto_push = auto_push;
            settings.save(&dir)?;
        }
        SubscriptionAction::Test {
            worker_url,
            admin_token,
        } => {
            let origin = worker_origin(&worker_url)?;
            let mut token = admin_token.trim();
            if token.is_empty() && origin == settings.worker_url {
                token = &settings.admin_token;
            }
            let response = worker_request("GET", &origin, "/api/health", token, &proxy, None)?;
            if response["service"] != "azureip-subs"
                || response["encryption"] != true
                || response["kv_bound"] != true
            {
                return Err("Worker 的 KV 或加密密钥尚未配置".into());
            }
        }
        SubscriptionAction::Add => {
            settings.groups.push(Group::new("新分组")?);
            settings.save(&dir)?;
        }
        SubscriptionAction::Edit {
            id,
            name,
            mut selected,
        } => {
            let index = settings.group_index(&id)?;
            let group = &mut settings.groups[index];
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
                return Err("分组名称须为 1–64 字符".into());
            }
            let nodes = group.nodes(&dir)?;
            selected.sort();
            selected.dedup();
            if selected
                .iter()
                .any(|name| nodes.iter().filter(|node| &node.name == name).count() != 1)
            {
                return Err("所选节点不存在或名称重复".into());
            }
            group.name = name.into();
            group.selected = selected;
            settings.save(&dir)?;
        }
        SubscriptionAction::Import { id, clash_file } => {
            let path = if let Some(file) = clash_file {
                let relative = Path::new(&file);
                if relative.file_name() != Some(relative.as_os_str()) {
                    return Err("Clash 配置文件名无效".into());
                }
                Some(clash_dir.join("profiles").join(relative))
            } else {
                picked
            };
            if let Some(path) = path {
                let index = settings.group_index(&id)?;
                import_template(&dir, &mut settings, index, &path, &ip)?;
            }
        }
        SubscriptionAction::Push { id, reset } => {
            if app
                .state::<AppState>()
                .swapping
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err("正在换 IP，请稍后推送".into());
            }
            let index = settings.group_index(&id)?;
            publish(&dir, &mut settings, index, &ip, &proxy, reset)?;
        }
        SubscriptionAction::Copy { id } => {
            let group = &settings.groups[settings.group_index(&id)?];
            if !group.has_link(&settings.worker_url) {
                return Err("请先生成订阅链接".into());
            }
            link = Some(format!(
                "{}/s/{}/{}",
                settings.worker_url, group.id, group.token
            ));
        }
        SubscriptionAction::Delete { id } => {
            let index = settings.group_index(&id)?;
            let group = &settings.groups[index];
            if group.uploaded_to == settings.worker_url {
                worker_request(
                    "DELETE",
                    &settings.worker_url,
                    &format!("/api/sub/{id}"),
                    &settings.admin_token,
                    &proxy,
                    None,
                )?;
            }
            let removed = settings.groups.remove(index);
            settings.save(&dir)?;
            if let Some(template) = removed.template {
                let _ = fs::remove_file(dir.join(template.file));
            }
        }
    }
    Ok(settings.view(&dir, link))
}

pub fn push_after_swap(app: AppHandle, ip: String) {
    thread::spawn(move || {
        let result = auto_push(&app, &ip);
        if let Err(e) = result {
            push_log(
                &app.state::<AppState>().inner,
                "WARN",
                &format!("自动推送订阅失败：{e}"),
            );
        }
        let _ = app.emit("subscriptions-updated", ());
    });
}

fn auto_push(app: &AppHandle, swapped_ip: &str) -> Result<(), String> {
    let store = app.state::<SubscriptionStore>();
    let _lock = store.0.lock().map_err(|_| "订阅状态锁异常")?;
    let dir = subscription_dir();
    if !dir.join("settings.dat").exists() {
        return Ok(());
    }
    let mut settings = Settings::load(&dir)?;
    if !settings.auto_push {
        return Ok(());
    }
    let (ip, proxy, _) = current_target(app)?;
    if ip != swapped_ip {
        return Ok(());
    }
    let state = app.state::<AppState>();
    for index in 0..settings.groups.len() {
        let group = &settings.groups[index];
        if group.template.is_none() || group.selected.is_empty() {
            continue;
        }
        let name = group.name.clone();
        match publish(&dir, &mut settings, index, &ip, &proxy, false) {
            Ok(()) => push_log(&state.inner, "INFO", &format!("已自动推送订阅「{name}」")),
            Err(e) => push_log(
                &state.inner,
                "WARN",
                &format!("订阅「{name}」推送失败：{e}"),
            ),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_settings_have_no_worker_address() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(dir.path()).unwrap();
        assert!(settings.worker_url.is_empty());
        assert!(settings.admin_token.is_empty());
    }
}
