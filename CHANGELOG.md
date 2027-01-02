# 变更与审计日志 (CHANGELOG)

本文件记录 **AzureIP Guard** 每一轮的架构调整、功能变更、问题修复、涉及文件与验收状态，便于后续版本审计与回溯。

---

## [v0.2.3] - 2027-01-02

- 手动和后台刷新账单时，检测到多个静态公网 IPv4 或未绑定地址就自动复查。核实归属及绑定状态后释放目标 VM 的闲置地址，失败时空闲重试。
- 释放后重新读取地址数量并更新固定费和月费预测，已入账费用按 Azure 上报值显示。旧版遗留地址可根据失败记录及托管标签核对。

## [v0.2.2] - 2027-01-02

- 手动、定时和看门狗换 IP 成功或失败后，检查并释放本次换 IP 遗留的闲置公网地址。清理前复核资源归属与网卡绑定，失败后保留任务，空闲时重试，重启后继续。
- 修正月费预测。按已入账的静态公网 IPv4 费用、完整日的小时单价和现有地址数量计算固定费，标准出站流量只估算超出免费额度的部分。已入账的其他费用只计一次。
- 费用页分列公网 IP、带宽和其他费用，并显示静态公网 IPv4 的数量和未绑定数量。

## [v0.2.1] - 2027-01-02

- 首页流量和费用显示本周期已上报的累计值，包含今天。费用页列出 UTC 今日零点前的累计值和今日新增。账单缺失时显示「--」。
- 流量和费用按各自的完整日数据和实际计费周期长度预测，支持跨年、自定义起始日和闰年。实测固定费折算、预算和余额可用天数也按实际周期计算。

## [v0.2.0] - 2027-01-02

- 新增「订阅」模块和本机 Clash、iPhone Stash 两个默认分组。导入时保留独立 YAML 副本，推送时按勾选的节点更新 `server`，支持手动推送、换 IP 后自动推送及链接重置。
- 提供可绑定自定义域名的 [Cloudflare Worker](cloudflare-worker/README.md)。KV 加密保存 YAML，Clash / Stash 通过带 Token 的 HTTPS 链接拉取。

## [v0.1.6] - 2026-12-30（按 VM IP 自动匹配 Clash 节点、同 IP 多节点同步与专用节点判定端口注入）

### 1. 版本与范围
- 版本号由 `0.1.5` 升级至 `0.1.6`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 全面升级 Clash 节点识别与连通性判定机制：杜绝无匹配节点时盲选无关机场节点，新增同 IP 多协议节点联动更新与专属 Azure 节点监听端口注入。

### 2. 主要变更
- **按 VM 公网 IP 自动匹配 Clash 节点与未匹配防呆（[clash.rs](src-tauri/src/clash.rs)、[lib.rs](src-tauri/src/lib.rs)、[main.ts](src/main.ts)）**：
  - 移除首次启动时盲选第 1 个节点或模糊按名称猜测的旧逻辑；绑定 VM 或启动时按 `server == VM公网IP` 精确扫描当前活跃配置并自动绑定目标节点；
  - 若当前活跃配置未匹配，不再乱选无关节点：自动扫描其余配置并在「Clash」页提示具体所在配置，同时在下拉框显示每个节点的 `server` 并将匹配节点置顶标注 `★ 匹配`，提供 **`按 VM IP 匹配`** 按钮；
  - **首页指引与看门狗安全拦截**：首页 `Clash节点` 指引仅在节点存在于活跃配置且 IP 与 VM 一致时置绿；Clash 卡片未匹配时显示 `未匹配`；在 `Clash 节点延迟 API` 模式下若未匹配有效节点，自动守护停在 `待选 Clash 节点` 不盲测、不误换 IP。
- **同 IP 多节点联动同步（[config.rs](src-tauri/src/config.rs)、[clash.rs](src-tauri/src/clash.rs)、[main.ts](src/main.ts)）**：
  - 新增默认开启的 `sync_same_ip_nodes` 配置项（「同时更新同配置中 IP 相同的其他节点」）；
  - 换 IP 时自动将同配置（及其他开启同步的配置）中 `server` 等于旧公网 IPv4 的全部同机节点（如同一台 Azure 上的 VLESS + Hysteria2）一并替换为新 IP，并选择性断开所有被更新节点的旧连接（仅匹配合法公网 IPv4，不误伤域名或内网节点）。
- **注入专属 Azure 节点判定端口 `azureip-guard-probe`（[clash.rs](src-tauri/src/clash.rs)、[lib.rs](src-tauri/src/lib.rs)、[main.ts](src/main.ts)）**：
  - 新增幂等监听更新器 `upsert_named_listener_in_yaml` 与 `ensure_node_probe_listener`：在确认目标节点存在于 `clash-verge.yaml` 后，分配空闲端口（优先 `17888 / 17894 / ...`）向 Clash 注入仅指向当前 Azure 节点的混合代理监听 `azureip-guard-probe` 并热重载；切换目标节点时原地更新其 `proxy:` 字段不产生重复监听；
  - 启动及绑定匹配节点时自动为未配置专用端口的机器注入（已有自定义可达端口时保留用户原配置），并在「连通」页「节点专用代理判定端口」旁提供 **`专用端口`** 一键注入按钮。
- **单元测试**：
  - 新增 `test_replace_same_ip_sibling_nodes_preserves_other_ips` 与 `test_upsert_node_probe_listener_creates_and_updates_in_place`（全部 13/13 通过）。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.6`）
- `src-tauri/src/config.rs`、`src-tauri/src/clash.rs`、`src-tauri/src/lib.rs`
- `src/main.ts`、`README.md`、`CHANGELOG.md`

### 4. 构建与发布
- 通过 `tsc --noEmit && vite build`、`cargo test --offline`（13/13）及实机 Clash Verge 集成验证；
- 构建 `AzureIP Guard_0.1.6_x64-setup.exe` 与 `azureip-guard.exe`，生成 `SHA256SUMS.txt`，推送 `main` 并发布 GitHub Release `v0.1.6`。

---

## [v0.1.5] - 2026-12-30（Clash 直连端口自动注入与 MFA 租户自动识别重试）

### 1. 版本与范围
- 版本号由 `0.1.4` 升级至 `0.1.5`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 解决新设备开箱即用时的两大阻塞点：无预配直连端口导致的 `az` / 基线连接失败，以及个人账号默认租户强制 MFA（`AADSTS50076`）导致的首次登录失败。

### 2. 主要变更
- **Clash `DIRECT` 直连端口自动检测与主动注入（[clash.rs](src-tauri/src/clash.rs)、[config.rs](src-tauri/src/config.rs)、[lib.rs](src-tauri/src/lib.rs)、[main.ts](src/main.ts)）**：
  - 移除 `AppConfig::default()` 中写死的 `http://127.0.0.1:7889` 与 `http://127.0.0.1:7888`；全新安装时自动识别 Clash `mixed-port` 作为代理端口默认值。
  - 新增 `ensure_direct_listener` 与幂等 YAML 注入器 `inject_direct_listener_in_yaml`：
    - 已有可用直连端口（如用户已配置 `proxy: DIRECT`）时直接复用，**零文件修改、零重载**；
    - 未检测到直连监听（或配置指向失效本地端口）且 Clash Mihomo 在线时，避开配置与本机所有已占端口（优先 `7889 / 17889 / ...`），自动向 `clash-verge.yaml` 与当前活跃配置（同时兼容 `local` 与 `remote` 订阅）注入 `azureip-guard-direct`（`type: mixed, listen: 127.0.0.1, proxy: DIRECT`），通过命名管道 `payload` 热重载立即生效，校验端口可达并自动持久化至 `azure_direct_proxy`；
    - Clash 未运行时优雅回退系统直连，不阻塞 `az` CLI 执行。
  - 在启动、安装 CLI、登录及换 IP 前自动保障直连端口就绪；在「连通」页「Azure 直连端口」旁新增 **`自动注入`** 一键按钮。
- **Azure 登录 MFA（`AADSTS50076` / `AADSTS50079`）租户自动识别与重试（[azure.rs](src-tauri/src/azure.rs)、[lib.rs](src-tauri/src/lib.rs)、[main.ts](src/main.ts)）**：
  - 浏览器登录与设备码登录在未填写租户 ID 首次失败时，自动解析 `AADSTS50076 / AADSTS50079 / Status_InteractionRequired / az login --tenant` 中的真实租户 UUID（自动排除 ARM 应用 ID 与 Trace/Correlation ID）；
  - 自动将识别到的租户 ID 写入配置、实时回填至界面输入框，并立刻自动重新拉起带 `--tenant <UUID>` 的浏览器/设备码登录以触发微软 MFA 二次验证；
  - 同步优化 MFA 报错中文提示。
- **单元测试**：
  - 新增 `test_inject_direct_listener_when_missing_or_existing`（覆盖无 `listeners:`、已有其他 listener、空数组 `listeners: []`、已有 `DIRECT` 幂等跳过 4 类场景）与 `test_extract_mfa_required_tenant`。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.5`）
- `src-tauri/src/config.rs`、`src-tauri/src/clash.rs`、`src-tauri/src/azure.rs`、`src-tauri/src/lib.rs`
- `src/main.ts`、`README.md`、`CHANGELOG.md`

### 4. 构建与发布
- 通过 `tsc --noEmit && vite build`、`cargo test --offline`（11/11）及实机 Clash Verge 集成验证；
- 构建 `AzureIP Guard_0.1.5_x64-setup.exe` 与 `azureip-guard.exe`，生成 `SHA256SUMS.txt`，推送 `main` 并发布 GitHub Release `v0.1.5`。

---

## [v0.1.4] - 2026-12-29（动态月均预算、消费节奏颜色分级与超速感叹号预警）

### 1. 版本与范围
- 版本号由 `0.1.3` 升级至 `0.1.4`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 窗口尺寸保持 `412×620` 不变，升级首页 4 列用量与费用卡片及「费用」配置页的预算评估能力。

### 2. 主要变更
- **后端动态免费额度、真实单价与消费节奏重算（[config.rs](src-tauri/src/config.rs)、[azure.rs](src-tauri/src/azure.rs)、[lib.rs](src-tauri/src/lib.rs)）**：
  - 优先从 `Microsoft.Consumption/usageDetails` 解析真实账单明细，同订阅跨月月初自动沿用缓存，缺失数据时平滑回退至微软官方标准价：
    - **动态免费流量总额**：自动识别 `Standard Data Transfer Out`（100G）与附加 `- Free` 档（如 12 个月免费服务 15G，合计 115G）；未用超或无账单数据时回退配置兜底值（默认官方 100G）；
    - **真实超额流量单价**：有付费出站行时直接按 `costInBillingCurrency / quantity` 结算真实单价；无付费行时按 VM 所在区域采用微软官方分区价（欧美 Zone 1 `$0.087/G`、亚太/中东/非洲 Zone 2 `$0.12/G`、南美 Zone 3 `$0.181/G`）乘以官方汇率；
    - **真实月固定支出**：有 ≥ 2 天非带宽付费行时，按已出账非带宽支出折算 30 天真实固定月费（自动涵盖静态 IP 与其他付费资源）；无数据时回退配置的官方静态 IP 兜底价。
  - 每次刷新流量与账单、或保存费用配置时自动重算：
    - 周期已过天数 `cycle_elapsed_days`（`Cost API` 按自然月 1 日起算，其余按配置的统计起始日起算，最小取 `1`）；
    - 预计整月花费 `a = max(线性外推, 固定月费 + max(0, 预计本月流量 - 免费流量) × 真实超额单价)`，采用**阶梯计费预测模型**，确保流量端「预计流量 vs 可用流量」与费用端「预计费用 vs 月预算」数学完全等价；
    - 动态月均可用预算 `c = min(余额, 余额 / 剩余天数 × 30)`（剩余不足 30 天按当前余额封顶，缺失余额或到期日时不误报红）。
  - 消费状态颜色分级（方案一）：
    - **红色（最高优先级）**：本月实际花费 `b > c`；
    - **深色（正常）**：预计整月花费 `a < 固定扣费 + 1`；
    - **琥珀黄（高于固定费）**：其余情况（`a ≥ 固定扣费 + 1` 且未超红线）；
    - **超速感叹号 `!`**：周期第 3 天起（防月初前 2 天单日波动误报），当 `a > c` 时标记 `cost_overspeed = true`。
  - 新增单元测试覆盖 `usageDetails` 动态识别（115G 赠费订阅、月中跨档识别、100G 常规订阅）、官方分区流量单价及消费节奏 6 类边界场景。
- **首页 4 列对称布局与全列独立悬浮简报（[main.ts](src/main.ts)、[style.css](src/style.css)）**：
  - **「余额」列**下方新增每月可用预算（如 `¥ 38.7/月`），4 列（流量 / 本月使用 / 余额 / 到期日）全部对齐为上下两行对称结构；
  - **「本月使用」列**按最新节奏规则着色，消费超速时在金额右侧追加紧凑红色 `!` 徽标；
  - **4 列均支持独立无延迟悬浮简报**（首尾列自动左/右对齐防裁切）：
    - 流量：预计本月使用流量 + 根据余额按超额单价（`$0.12/G` 按官方汇率折算）计算的每月可用流量；
    - 本月使用：费用节奏状态、预计本月使用金额 + 每月最多可用金额以撑到到期日；
    - 余额：预计每月可用金额与剩余天数说明；
    - 到期日：结合当前消费速率评估「预计可正常使用结束」或预计提前耗尽天数/日期。
- **「费用」页新增消费节奏与动态预算详情卡（[main.ts](src/main.ts)、[style.css](src/style.css)）**：
  - 展示本周期已过天数、预计本月流量/余额可用流量、预计本月花费、固定费参考线、剩余天数、每月可用预算、到期可持续评估及颜色/超速判定图例。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.4`）
- `src-tauri/src/config.rs`、`src-tauri/src/azure.rs`（动态月预算与节奏重算逻辑、缓存字段与单元测试）
- `src/main.ts`、`src/style.css`（首页余额下排月均预算、超速 `!` 徽标、悬浮简报气泡、「费用」页消费节奏详情卡）
- `README.md`、`CHANGELOG.md`

### 4. 构建与发布
- 通过 `tsc --noEmit && vite build`、`cargo test --offline`（9/9）；
- 构建 `AzureIP Guard_0.1.4_x64-setup.exe` 与 `azureip-guard.exe`，生成 `SHA256SUMS.txt`，推送 `main` 并发布 GitHub Release `v0.1.4`。

---

## [v0.1.3] - 2026-12-29（「关于」页重构、历史 10 条上限与 README 重写）

### 1. 版本与范围
- 版本号由 `0.1.2` 升级至 `0.1.3`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 重构第 6 个配置标签页为「关于」，精简卡片结构，重写 `README.md`，并发布 GitHub Release `v0.1.3`。

### 2. 主要变更
- **标签页改名与布局调整**：
  - 原 `历史` 标签页改名为 **`关于`**（`CLI | 连通 | 守护 | 费用 | Clash | 关于`）；
  - 移除「快捷维护」卡片；
  - 卡片顺序调整为：**版本与更新 $\to$ 关于 $\to$ IP 更换历史**。
- **新增「关于」卡片**：
  - 第一排左右按钮：`作者首页 zakee.fun`（`https://zakee.fun`）与 `开源首页`（`https://github.com/zakee039/azureip`）；
  - 第二排左右按钮：`爱发电`（`https://ifdian.net/a/zakee/plan`）与 `感谢微软`（彩蛋交互按钮，每次点击在按钮上方冒出上升淡出的随机小爱心，支持连续点击叠加，无实际副作用）。
- **IP 更换历史限制 10 条**：
  - 后端 [config.rs](src-tauri/src/config.rs)（`MAX_HISTORY_ITEMS = 10`）与前端展示统一最多保留并展示最近 10 条 IP 更换记录，随页面自然下滑查看。
- **重写 `README.md`**：
  - 按 `v0.1.3` 最新模块架构与功能重写项目文档，补充模块总览表、下载安装指引、4 步快速上手与作者/爱发电链接。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.3`）
- `src-tauri/src/config.rs`（历史记录上限收紧至 10 条）
- `src/main.ts`、`src/style.css`（「关于」标签页改名与卡片重排、外链按钮、小爱心动效、移除快捷维护）
- `README.md`、`CHANGELOG.md`

### 4. 构建与发布
- 通过 `tsc --noEmit && vite build`、`cargo test --offline`（4/4）；
- 构建 `AzureIP Guard_0.1.3_x64-setup.exe` 与 `azureip-guard.exe`，推送 `main` 并发布 GitHub Release `v0.1.3`。

---

## [v0.1.2] - 2026-12-29（界面与日志文案通用化精简）

### 1. 版本与范围
- 版本号由 `0.1.1` 升级至 `0.1.2`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 清理全部 UI 卡片标题、提示文字、后端日志和 README 中的冗余括号注释与特定场景词汇（如「板块一/二」「校园网」「学生订阅」「学校账号」「防扣费」「防 TUN 死锁」「与首页同步」等），统一为简洁通用的开源产品文案。

### 2. 主要文案精简项
- **`连通` 页**：`板块一：代理端口与连通性探测` $\to$ `代理端口与连通性探测`；移除节点延迟 API 描述中的具体节点名括号；`板块二：直连端口与校园网基线` $\to$ `直连端口`；`Azure 直连端口（防 TUN 死锁）` $\to$ `Azure 直连端口`；`校园网直连基线自检` $\to$ `直连基线自检`。
- **`守护` 页**：`自动换 IP 守护（断网触发 · 与首页同步）` $\to$ `自动换 IP 守护`；`自动换 IP（定时轮换 · 无论通不通）` $\to$ `自动换 IP（定时轮换）`；`换 IP 策略（学生订阅优化）` $\to$ `换 IP 策略`；`先删后建（学生订阅推荐 · 立刻释放旧 IP）` $\to$ `先删后建（立刻释放旧 IP）`；提示语中的「校园网直连正常」统一为「直连正常」。
- **`CLI` / `费用` / `Clash` / 状态徽章与后端日志**：`绑定的 Azure 虚拟机（VM）` $\to$ `目标虚拟机`；`闲置公网 IP 清理（防扣费）` $\to$ `闲置公网 IP 清理`；`当前流量与账单（原生币种 ...）` $\to$ `当前流量与账单`；`本月固定扣费（USD · 如单个静态 IP 月费）` $\to$ `本月固定扣费（USD）`；所有「校园网离线 / 校园网直连异常」统一为「直连离线 / 直连基线异常」；所有「学生订阅 / 学校账号」提示统一为通用 Azure 账号描述。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.2`）
- `src/main.ts`、`src-tauri/src/azure.rs`、`src-tauri/src/clash.rs`、`src-tauri/src/lib.rs`、`README.md`、`CHANGELOG.md`

### 4. 构建与发布
- 通过 `tsc --noEmit && vite build`、`cargo test --offline`（4/4）；
- 构建 `AzureIP Guard_0.1.2_x64-setup.exe` 与 `azureip-guard.exe`，推送 `main` 并发布 GitHub Release `v0.1.2`。

---

## [v0.1.1] - 2026-12-29（模块重构、定时无条件轮换 IP 与首页指引）

### 1. 版本与范围
- 版本号由 `0.1.0` 升级至 `0.1.1`（同步更新 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`）。
- 窗口尺寸保持 `412×620` 不变，本次仅本地编译安装包与绿色版，暂不推送 GitHub。

### 2. 模块结构重构（6 个配置标签页）
旧结构：`CLI | VM | 费用 | 守护 | Clash | 历史`  
新结构：**`CLI | 连通 | 守护 | 费用 | Clash | 历史`**

- **`CLI`（合并原 CLI + VM）**
  - 收拢「Azure CLI 运行环境（安装/升级 MSI、检测）」「账号授权与订阅（浏览器/设备码登录、租户 ID、切订阅）」「绑定的 Azure 虚拟机（VM 扫描绑定、网络详情）」「闲置公网 IP 清理」。
  - 原 CLI 下的「Azure 直连通道」迁移至 `连通`；原 VM 下的「换 IP 策略」迁移至 `守护`。
- **`连通`（新增连通性模块，分两大板块）**
  - **板块一：代理端口与连通性探测**：探测方式切换（`Clash 节点延迟 API` / `经本地代理端口直测`）、本地代理端口配置（默认 `http://127.0.0.1:7888`）与独立 `测通` 按钮及内联结果展示、连通性测试 URL（`generate_204`）与超时。
  - **板块二：直连端口与校园网基线**：Azure 直连端口配置（默认 `http://127.0.0.1:7889`）与 `测通` 按钮、校园网直连基线自检开关与基线 URL、异常复检次数与复检间隔。
- **`守护`（收拢所有自动换 IP 与策略配置）**
  - **自动换 IP 守护（断网触发）**：与首页 6 段滑块（`关 / 1分 / 2分 / 5分 / 10分 / 30分`）实时双向同步，含换后冷却与每日换 IP 上限设置。
  - **自动换 IP（定时轮换 · 无论通不通）**：新增 6 段滑块 **`关闭 / 4H / 12H / 1D / 3D / 7D`**；持久化上次换 IP 时间戳 `last_rotate_epoch`（任意手动/断网守护/定时换 IP 成功后自动重置计时起点），跨重启续算周期；到点后先校验校园网直连基线与每日上限，畅通即无条件轮换 IP 并热重载 Clash；历史记录标记为 `定时轮换`。
  - **换 IP 策略**：保留「先删后建（学生订阅推荐，立刻释放旧 IP）」「先建后删」与「撞到相同 IP 自动重试一次」。
- **首页 4 步状态指引条（不改变 `412×620` 窗口大小）**
  - 在「Azure 状态 / 开机自启」下方新增紧凑单行指引：`Azure登录 › 绑定VM › 设置守护 › Clash节点`。
  - 每一项均可点击直达对应模块（`Azure登录` / `绑定VM` 自动平滑滚动定位到 `CLI` 对应卡片），满足完成条件自动置绿并显示 `✓`：
    - `Azure登录`：CLI 已安装且账号已授权；
    - `绑定VM`：已绑定目标资源组与虚拟机；
    - `设置守护`：已开启断网自动守护或定时轮换任一项；
    - `Clash节点`：Clash Verge 目录有效、Mihomo 内核在线且已识别到目标节点当前 IP。
- **双更新模块（对齐 `agentdock-launcher`）**
  - 首页与设置页统一底部版本号栈（点击跳转「历史」页「版本与更新」卡片）与右侧双更新按钮（点击并行检查 **AzureIP Guard 本体** `zakee039/azureip` 与 **Azure CLI** `Azure/azure-cli` 最新 Release）。
  - 网络请求优先经配置的代理端口，失败自动回退直连端口/系统直连。
  - 发现 Guard 新版本自动弹出发布说明确认框；执行更新时下载新版 `azureip-guard.exe`、校验 PE 头与 `SHA256SUMS.txt` 中对应 `azureip-guard.exe` 的精确哈希，并通过隐藏 PowerShell 脚本原子替换当前程序并自动重启（失败自动回滚）。
  - 发现 Azure CLI 新版本支持一键下载安装官方最新 64 位 MSI。

### 3. 涉及文件
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（版本号 `0.1.1`）
- `src-tauri/src/config.rs`（新增 `auto_rotate_hours`、`last_rotate_epoch` 持久化字段）
- `src-tauri/src/updater.rs`（新增双检查更新、`SHA256SUMS.txt` 按文件名精确校验与自替换重启引擎）
- `src-tauri/src/lib.rs`（新增 `set_auto_rotate_hours`、`test_proxy_port`、`check_guard_updates`、`check_az_cli_updates`、`run_guard_update` 命令；看门狗集成定时无条件轮换调度与每日上限/校园网基线保护）
- `src-tauri/src/azure.rs`（同步错误提示里的标签页名称为 `CLI`）
- `src/main.ts`、`src/style.css`（6 标签重构、首页 4 步指引条、底部统一双更新入口、「版本与更新」卡片与更新确认弹窗）

### 4. 本地构建与验收
- TypeScript 检查与前端打包（`tsc --noEmit && vite build`）通过；
- Rust 单元测试（`cargo test --offline`）4/4 通过，实网双检查更新测试（`zakee039/azureip` 与 `Azure/azure-cli`）通过；
- 本地产物生成：`azureip-guard.exe` 与 `AzureIP Guard_0.1.1_x64-setup.exe`（2.99 MiB），发布至 GitHub Release `v0.1.1`。

---

## [v0.1.0] - 2026-12-29（首发与发布前迭代记录）

以下按执行轮次归档首发 `v0.1.0` 的全部开发、修复与发布记录（对应 Git 提交 `59c8d5f91c3daf02e333db2f682fbecb3a2ff02f`）：

### 第 1 轮：初始架构与核心链路搭建
- 参照 `agentdock-launcher` 建立 Tauri 2 + Rust + TypeScript 单文件便携启动器（`412×620`、关闭窗口销毁 WebView 低内存后台托盘、`--background` 开机自启、单实例锁）。
- 实现 Azure CLI 路径自动检测、官方 64 位 MSI 下载安装、浏览器/设备码登录、订阅与 VM 自动扫描、学生订阅「先删后建」换 IP（解绑 $\to$ 立即删除旧公网 IP $\to$ 按原区域/SKU/可用区创建并绑定新 IP）与孤儿 IP 清理。
- 适配本地 Clash Verge Rev（服务模式 + TUN）：
  - 发现服务模式命名管道 `verge-mihomo-production-*`，直接调用 `/proxies/{node}/delay` 测 Google `generate_204`；
  - 解决服务模式 `SAFE_PATHS` 限制，改用 `PUT /configs?force=true` 的 `payload` 内存直载模式实现免提权热重载；
  - 原地更新 YAML 节点 `server:` 字段（不留 `.bak` 备份），热重载后仅选择性关闭该节点的旧连接；
  - 所有 `az` 命令与国内基线检查走本地 Clash `DIRECT` 端口（`127.0.0.1:7889`）避免 TUN 死锁。

### 第 2 轮：Azure CLI 2.94.1 登录兼容与日志落盘
- 修复浏览器登录受 Windows WAM 绑死本机账号的问题：禁用 `AZURE_CORE_ENABLE_BROKER_ON_WINDOWS` 与 `AZURE_CORE_LOGIN_EXPERIENCE_V2`，支持可选填写租户 ID / 目录域名（`--tenant`）。
- 修复 Azure CLI 2.94.1 设备码 URL 变更为 `https://login.microsoft.com/device` 导致的未弹窗问题，新增取消登录强制回收子进程。
- 对齐官方 `az.cmd` 调用参数（`-IBm azure.cli`、`AZ_INSTALLER=MSI`、`PYTHONUNBUFFERED=1`），并将运行日志持久化写入 `%LOCALAPPDATA%\AzureIPGuard\runtime.log`。

### 第 3 轮：4 列流量/费用/余额/到期日卡片与紧凑布局还原
- 新增主界面 4 列卡片（流量 / 本月使用 / 余额 / 到期日）与「费用」配置页：
  - 通过 Azure Monitor `Network Out Total` 实时拉取本周期出站流量并对比每月免费 `100G`；
  - 依次探测 `CostManagement/query`、`Consumption/usageDetails` 拉取本月消费；
  - 修正余额接口：移除对 `Education/grants` 中 `offerCap`（总赠费 `$100`）的误读，改为通过 `Microsoft.Consumption/credits/balanceSummary` 读取微软官方实时剩余余额（`estimatedBalanceInBillingCurrency`）与官方当月汇率，并从 `grants`/`lots` 读取到期日。
- 恢复紧凑窗口尺寸为 `412×620`（微调卡片内边距与间距，保持零滚动条）。
- 新增设置页全局悬浮提示条 `.global-toast`、按钮内联状态提示，以及全局 `render()` 滚动位置/未保存输入/输入框焦点保持（杜绝点击页面底部按钮跳回顶部）。

### 第 4 轮：原生币种直显、更新周期与主页快捷刷新
- 移除手动「显示币种」与「手动汇率」配置，直接展示 Azure 接口返回的原生币种，本地固定月费（USD，默认 `$3.65`）自动按微软官方汇率折算。
- 新增流量/费用自动更新周期分段选择（`1H / 4H / 12H / 1D / 3D`），后台检查线程改为每 10 分钟检查一次是否到期（跨重启按 `updated_epoch` 续算）。
- 主页 4 列卡片右上角新增独立刷新小圆圈按钮，点击不跳转设置页、刷新期间持续旋转。

### 第 5 轮：隐私脱敏、Windows NSIS 安装包构建与 GitHub 发布
- 清理源码与单测中残留的个人示例标识，改为首次启动自动识别 Clash 活跃配置中的 Azure 节点。
- 配置当前用户免提权 NSIS 安装包，构建 `AzureIP Guard_0.1.0_x64-setup.exe` 与便携版 `azureip-guard.exe`，生成 `SHA256SUMS.txt`。
- 新增 `.github/workflows/release.yml`，推送 `main` 与 `v0.1.0` Release 至 `https://github.com/zakee039/azureip` 并完成远端核验。
