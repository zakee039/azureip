//! A swap can fail after Azure accepted an operation. Keep the original scope
//! on disk until Azure confirms the unused addresses have actually gone.
use crate::{azure, config};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub static IP_OPERATIONS: Mutex<()> = Mutex::new(());

fn directory() -> PathBuf {
    config::app_data_dir().join("pending-ip-checks")
}

#[derive(Serialize, Deserialize)]
pub struct Check {
    subscription: String,
    group: String,
    vm: String,
    nic: String,
    previous_name: String,
    previous_address: String,
    #[serde(default)]
    previous_guid: String,
    #[serde(skip)]
    file: PathBuf,
}

impl Check {
    pub fn begin(target: &config::AzureTargetConfig) -> Result<Self, String> {
        if !target.is_configured() || target.subscription_id.trim().is_empty() {
            return Err("请先绑定 Azure 订阅和目标 VM".into());
        }
        let dir = directory();
        fs::create_dir_all(&dir).map_err(|e| format!("创建公网 IP 待检查目录失败: {e}"))?;
        let check = Self {
            subscription: target.subscription_id.trim().into(),
            group: target.resource_group.clone(),
            vm: target.vm_name.clone(),
            nic: target.nic_name.clone(),
            previous_name: target.pip_name.clone(),
            previous_address: target.last_known_ip.clone(),
            previous_guid: String::new(),
            file: dir.join(format!("{}.json", chrono::Utc::now().timestamp_micros())),
        };
        check.save()?;
        Ok(check)
    }

    fn save(&self) -> Result<(), String> {
        let dir = self.file.parent().ok_or("缺少公网 IP 待检查目录")?;
        let file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file(), self).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(&self.file)
            .map_err(|e| format!("保存公网 IP 待检查任务失败: {e}"))?;
        Ok(())
    }

    pub fn remember_network(&mut self, net: &azure::VmNetworkInfo) -> Result<(), String> {
        self.nic.clone_from(&net.nic_name);
        // A prior detach may already have succeeded even when the CLI reported failure.
        if !net.pip_name.is_empty() {
            self.previous_name.clone_from(&net.pip_name);
            self.previous_address.clone_from(&net.current_ip);
            self.previous_guid.clone_from(&net.pip_resource_guid);
        }
        self.save()
    }

    fn owns(&self, ip: &Value) -> bool {
        let Some(name) = ip["name"].as_str().filter(|name| !name.is_empty()) else {
            return false;
        };
        let expected = format!(
            "/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Network/publicIPAddresses/{}",
            self.subscription, self.group, name
        );
        if !ip["id"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(&expected))
        {
            return false;
        }
        let tags = &ip["tags"];
        let managed = tags["managed-by"] == "azureip-guard";
        if let Some(owner) = tags["azureip-guard-vm"].as_str() {
            return managed && owner.eq_ignore_ascii_case(&self.vm);
        }
        // Legacy Guard IPs have only the managed-by tag. An untagged address
        // must have been observed on this NIC, with its Azure resource GUID.
        if !name.eq_ignore_ascii_case(&self.previous_name) {
            return false;
        }
        if !self.previous_guid.is_empty() {
            return ip["resourceGuid"] == self.previous_guid;
        }
        managed && !self.previous_address.is_empty() && ip["ipAddress"] == self.previous_address
    }

    fn reconcile(
        &self,
        keep: Option<&str>,
        mut az: impl FnMut(&[&str]) -> Result<String, String>,
        mut released: impl FnMut(&str),
    ) -> Result<(), String> {
        let list = [
            "network",
            "public-ip",
            "list",
            "-g",
            &self.group,
            "-o",
            "json",
        ];
        let items: Vec<Value> =
            serde_json::from_str(&az(&list)?).map_err(|e| format!("解析公网 IP 列表失败: {e}"))?;
        let mut candidates = Vec::new();
        // An empty/partial inventory immediately after binding needs a second
        // check, even if it contains no obvious orphans.
        let mut pending = keep.is_some_and(|name| {
            !items.iter().any(|ip| {
                ip["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    && self.owns(ip)
                    && !unbound(ip)
            })
        });
        for ip in &items {
            if !self.owns(ip) {
                continue;
            }
            if !settled(ip) {
                pending = true;
            } else if unbound(ip)
                && !keep.is_some_and(|name| {
                    ip["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
            {
                candidates.push(ip);
            }
        }
        if !candidates.is_empty() {
            if self.nic.is_empty() {
                return Err("尚未确认目标网卡".into());
            }
            // Read the NIC independently: the public IP list can lag a bind.
            let nic: Value = serde_json::from_str(&az(&[
                "network",
                "nic",
                "show",
                "-g",
                &self.group,
                "-n",
                &self.nic,
                "-o",
                "json",
            ])?)
            .map_err(|e| format!("解析目标网卡失败: {e}"))?;
            if nic["provisioningState"] != "Succeeded" {
                return Err("网卡状态尚未稳定".into());
            }
            let configs = nic["ipConfigurations"]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or("无法核对网卡的 IP 绑定")?;
            let mut deleted = Vec::new();
            for item in candidates {
                let name = item["name"].as_str().ok_or("缺少公网 IP 名称")?;
                let id = item["id"].as_str().ok_or("缺少公网 IP 资源 ID")?;
                if configs.iter().any(|c| {
                    let pip = c.get("publicIPAddress").unwrap_or(&c["publicIpAddress"]);
                    !pip.is_null()
                        && pip["id"]
                            .as_str()
                            .is_none_or(|v| v.eq_ignore_ascii_case(id))
                }) {
                    pending = true;
                    continue;
                }
                // Recheck ownership, identity and all associations immediately before delete.
                let live: Value = serde_json::from_str(&az(&[
                    "network",
                    "public-ip",
                    "show",
                    "-g",
                    &self.group,
                    "-n",
                    name,
                    "-o",
                    "json",
                ])?)
                .map_err(|e| format!("解析公网 IP 详情失败: {e}"))?;
                if !self.owns(&live)
                    || live["id"] != item["id"]
                    || live["resourceGuid"].as_str().is_none_or(str::is_empty)
                    || live["resourceGuid"] != item["resourceGuid"]
                    || live["ipAddress"] != item["ipAddress"]
                    || !settled(&live)
                    || !unbound(&live)
                {
                    pending = true;
                    continue;
                }
                az(&[
                    "network",
                    "public-ip",
                    "delete",
                    "-g",
                    &self.group,
                    "-n",
                    name,
                ])?;
                deleted.push(name);
            }
            if !deleted.is_empty() {
                let after: Vec<Value> = serde_json::from_str(&az(&list)?)
                    .map_err(|e| format!("复核公网 IP 列表失败: {e}"))?;
                for name in deleted {
                    if after.iter().any(|ip| {
                        ip["name"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    }) {
                        pending = true;
                    } else {
                        released(name);
                    }
                }
            }
        }
        if pending {
            return Err("公网 IP 绑定或释放状态尚未稳定".into());
        }
        Ok(())
    }

    fn run(
        &self,
        keep: Option<&str>,
        az: impl FnMut(&[&str]) -> Result<String, String>,
        released: impl FnMut(&str),
    ) -> Result<(), String> {
        self.reconcile(keep, az, released)?;
        fs::remove_file(&self.file).map_err(|e| e.to_string())
    }

    pub fn finish(&self, proxy: &str, keep: Option<&str>, mut log: impl FnMut(&str, &str)) {
        let result = self.run(
            keep,
            |args| {
                let mut args = args.to_vec();
                args.extend(["--subscription", &self.subscription]);
                azure::run_az(&args, proxy)
            },
            |name| log("INFO", &format!("已自动释放闲置公网 IP: {name}")),
        );
        match result {
            Ok(()) => log("INFO", "公网 IP 检查完成，本次换 IP 无待释放地址"),
            Err(e) => log("WARN", &format!("公网 IP 检查未完成，空闲时自动重试: {e}")),
        }
    }
}

fn settled(ip: &Value) -> bool {
    // A failed create may still leave an allocated IP. Wait out in-flight writes.
    matches!(
        ip["provisioningState"].as_str(),
        Some("Succeeded" | "Failed")
    )
}

pub fn unbound(ip: &Value) -> bool {
    ip["ipConfiguration"].is_null()
        && ip["ipConfigurationId"].is_null()
        && ip["natGateway"].is_null()
        && ip["linkedPublicIpAddress"].is_null()
        && ip["linkedPublicIPAddress"].is_null()
        && ip["servicePublicIpAddress"].is_null()
        && ip["servicePublicIPAddress"].is_null()
}

pub fn pending_files() -> impl Iterator<Item = PathBuf> {
    fs::read_dir(directory())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
}

pub fn load(file: &Path) -> Result<Check, String> {
    let bytes = fs::read(file).map_err(|e| e.to_string())?;
    let mut check: Check = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    check.file = file.to_owned();
    Ok(check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(dir: &Path) -> Check {
        Check {
            subscription: "sub".into(),
            group: "rg".into(),
            vm: "vm".into(),
            nic: "nic".into(),
            previous_name: "old".into(),
            previous_address: "192.0.2.1".into(),
            previous_guid: "initial".into(),
            file: dir.join("job.json"),
        }
    }

    fn ip(name: &str) -> Value {
        json!({
            "name": name, "ipAddress": "192.0.2.1", "provisioningState": "Succeeded",
            "resourceGuid": "initial",
            "id": format!("/subscriptions/sub/resourceGroups/rg/providers/Microsoft.Network/publicIPAddresses/{name}"),
            "tags": {"managed-by": "azureip-guard", "azureip-guard-vm": "vm"}
        })
    }

    fn nic() -> String {
        json!({"provisioningState":"Succeeded","ipConfigurations":[{"name":"primary"}]}).to_string()
    }

    #[test]
    fn a_successful_empty_check_clears_the_job_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let check = task(dir.path());
        check.save().unwrap();
        check.save().unwrap();
        let mut address = ip("current");
        address["ipConfiguration"] = json!({"id":"nic"});
        let list = |args: &[&str]| {
            assert_eq!(&args[..3], &["network", "public-ip", "list"]);
            Ok(json!([address]).to_string())
        };
        assert!(check.run(Some("missing"), list, |_| panic!()).is_err());
        load(&check.file)
            .unwrap()
            .run(Some("current"), list, |_| panic!())
            .unwrap();
        assert!(!check.file.exists());
    }

    #[test]
    fn reuse_of_a_previous_name_or_a_different_owner_never_proves_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let mut check = task(dir.path());
        let mut old = ip("old");
        old["tags"] = Value::Null;
        assert!(check.owns(&old));
        old["resourceGuid"] = json!("replacement");
        assert!(!check.owns(&old));
        check.previous_guid.clear();
        assert!(!check.owns(&old));
        old["tags"] = json!({"managed-by":"azureip-guard"});
        assert!(check.owns(&old));
        old["tags"]["azureip-guard-vm"] = json!("another");
        assert!(!check.owns(&old));
    }

    #[test]
    fn failed_detach_cleanup_resumes_after_restart_and_verifies_release() {
        let dir = tempfile::tempdir().unwrap();
        let check = task(dir.path());
        check.save().unwrap();
        let mut old = ip("old");
        old["tags"] = Value::Null; // originally bound before the app tagged new IPs
        assert!(check
            .run(
                None,
                |_| Err("Certificate verification failed".into()),
                |_| panic!()
            )
            .is_err());
        let saved = load(&check.file).unwrap();
        let mut exists = true;
        let mut deleted = 0;
        let mut released = Vec::new();
        let mut cli = |args: &[&str]| match args[1..3] {
            ["public-ip", "list"] if exists => Ok(json!([old]).to_string()),
            ["public-ip", "list"] => Ok("[]".into()),
            ["nic", "show"] => Ok(nic()),
            ["public-ip", "show"] => Ok(old.to_string()),
            ["public-ip", "delete"] => {
                deleted += 1;
                exists = false;
                Err("响应超时".into())
            }
            _ => panic!("Unexpected operation"),
        };
        assert!(saved.run(None, &mut cli, |_| panic!()).is_err());
        assert!(check.file.exists());
        load(&check.file)
            .unwrap()
            .run(None, &mut cli, |name| released.push(name.to_owned()))
            .unwrap();
        assert_eq!(deleted, 1);
        assert!(!check.file.exists());
        assert!(released.is_empty());
    }

    #[test]
    fn failed_bind_and_same_ip_retry_clean_only_the_unused_allocations() {
        let dir = tempfile::tempdir().unwrap();
        let check = task(dir.path());
        let mut bound = ip("active");
        bound["ipConfiguration"] = json!({"id":"nic"});
        let mut other_vm = ip("another-vm");
        other_vm["tags"]["azureip-guard-vm"] = json!("different");
        let mut unrelated = ip("reserved");
        unrelated["tags"] = Value::Null;
        let mut nat = ip("nat");
        nat["natGateway"] = json!({"id":"nat"});
        let mut wrong_scope = ip("foreign");
        wrong_scope["id"] = json!("/subscriptions/other/resourceGroups/rg/providers/Microsoft.Network/publicIPAddresses/foreign");
        let mut items = vec![
            bound,
            other_vm,
            unrelated,
            nat,
            wrong_scope,
            ip("failed-bind"),
            ip("duplicate"),
        ];
        let mut released = Vec::new();
        check
            .reconcile(
                Some("active"),
                |args| match args[1..3] {
                    ["public-ip", "list"] => Ok(json!(items).to_string()),
                    ["nic", "show"] => Ok(nic()),
                    ["public-ip", "show"] => Ok(ip(args[6]).to_string()),
                    ["public-ip", "delete"] => {
                        items.retain(|item| item["name"] != args[6]);
                        Ok(String::new())
                    }
                    _ => panic!("Unexpected operation"),
                },
                |name| released.push(name.to_owned()),
            )
            .unwrap();
        assert_eq!(released, ["failed-bind", "duplicate"]);
        assert_eq!(items.len(), 5);
    }

    #[test]
    fn never_delete_during_a_bind_or_after_the_resource_changed() {
        let dir = tempfile::tempdir().unwrap();
        let check = task(dir.path());
        let item = ip("active");
        for case in [
            "just-bound",
            "nic-bound",
            "rebound",
            "replaced",
            "updating",
            "nat",
        ] {
            let mut live = item.clone();
            let mut network: Value = serde_json::from_str(&nic()).unwrap();
            match case {
                "nic-bound" => {
                    network["ipConfigurations"][0]["publicIPAddress"] = json!({"id":item["id"]})
                }
                "rebound" => live["ipConfiguration"] = json!({"id":"nic"}),
                "replaced" => live["resourceGuid"] = json!("different"),
                "updating" => live["provisioningState"] = json!("Updating"),
                "nat" => live["natGateway"] = json!({"id":"gateway"}),
                _ => (),
            }
            let keep = (case == "just-bound").then_some("active");
            let result = check.reconcile(
                keep,
                |args| match args[1..3] {
                    ["public-ip", "list"] => Ok(json!([item]).to_string()),
                    ["nic", "show"] => Ok(network.to_string()),
                    ["public-ip", "show"] => Ok(live.to_string()),
                    _ => panic!("Unexpected delete: {case}"),
                },
                |_| panic!(),
            );
            assert!(result.is_err(), "{case}");
        }
    }

    #[test]
    fn delete_is_not_done_until_confirmed_by_azure() {
        let dir = tempfile::tempdir().unwrap();
        let check = task(dir.path());
        check.save().unwrap();
        let item = ip("old");
        let result = check.run(
            None,
            |args| match args[1..3] {
                ["public-ip", "list"] => Ok(json!([item]).to_string()),
                ["nic", "show"] => Ok(nic()),
                ["public-ip", "show"] => Ok(item.to_string()),
                ["public-ip", "delete"] => Ok(String::new()),
                _ => panic!("Unexpected operation"),
            },
            |_| panic!(),
        );
        assert!(result.is_err());
        assert!(check.file.exists());
    }
}
