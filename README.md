<p align="center">
  <img src="src/assets/icon.png" alt="AzureIP Guard" width="96" height="96" />
</p>

<h1 align="center">AzureIP Guard</h1>

<p align="center">
  轻量级 Windows Azure 公网 IP 自动检测、轮换与 Clash Verge Rev 同步启动器（Tauri 2 + Rust + TypeScript）
</p>

<p align="center">
  <a href="https://github.com/zakee039/azureip/releases">下载 Releases</a> ·
  <a href="CHANGELOG.md">更新日志</a> ·
  <a href="https://zakee.fun">作者首页</a> ·
  <a href="https://ifdian.net/a/zakee/plan">爱发电</a>
</p>

---

## 简介

**AzureIP Guard** 是一个面向 Windows 的轻量级桌面托盘工具，用于持续监控 Azure 虚拟机代理节点的连通性，并在节点异常或到达设定轮换周期时自动更换 Azure 公网 IP、立即释放旧 IP、同步更新本地 Clash Verge Rev 配置并无感热重载。

- **低后台占用**：关闭主窗口即销毁 WebView 进程，后台仅保留 Rust 系统托盘与守护线程；支持 `--background` 静默开机自启与点击左上角图标创建桌面快捷方式。
- **双模式自动换 IP**：支持**断网触发守护**（`1 / 2 / 5 / 10 / 30 分`）与**定时轮换**（`4H / 12H / 1D / 3D / 7D`，无论当前是否连通均按周期轮换）。
- **公网 IP 轮换与清理**：支持先删后建和先建后删。手动、定时和看门狗换 IP 成功或失败后自动复查。每次手动或定时刷新账单发现多个静态公网 IPv4 或未绑定地址时，再次复查并释放可确认由本程序为目标 VM 管理的闲置地址。检查或释放失败的任务保存在本地，程序每分钟空闲时重试，重启后继续。CLI 页保留手动扫描与清理。
- **双通道连通性探测、双专用端口自动注入与防误判**：支持经 Clash Verge Rev 命名管道直测指定节点访问 Google `generate_204`，也支持向 Clash 注入仅指向当前 Azure 节点的专用判定端口（`azureip-guard-probe`）独立直测；所有 `az` CLI 命令与直连基线自检经本地直连端口执行——若 Clash 中尚未配置 `DIRECT` 监听端口，启动时自动分配空闲端口并向 Clash 注入直连监听热重载生效（已有则直接复用），避免代理异常时被 TUN 规则阻断，并内置复检防抖、换后冷却与每日熔断保护。
- **Clash Verge Rev 智能匹配与同 IP 多节点无感热重载**：绑定 VM 时按公网 IP 自动精确匹配 Clash 节点（绝不盲选无关机场节点，未匹配时安全暂停守护并清晰引导）；换 IP 后原地更新目标节点及同配置下相同公网 IP 的多协议节点（如 VLESS + Hysteria2，不产生 `.bak` 备份），通过 Mihomo 命名管道 `payload` 热重载立即生效，且仅关闭被更换节点的旧连接。
- **流量、账单与动态预算**：首页累计包含当日已上报的费用和出站流量，预测只使用已上报的 UTC 完整日数据。静态公网 IPv4 按已入账费用加现有地址剩余时数估算，标准出站流量只对超出免费额度的部分估价。支持查看 Azure Monitor 本周期出站流量（对比每月免费 100G 额度）、账单原生币种消费、真实剩余余额与到期日，按「余额 / 剩余天数 × 实际周期天数」自动测算每月可用预算并展示消费节奏预警（支持悬浮简报、超速 `!` 提示与 `1H / 4H / 12H / 1D / 3D` 定时更新）；底部一键并行检查 **AzureIP Guard** 与 **Azure CLI** 更新，支持校验 `SHA256SUMS.txt` 后自动覆盖重启。

---

## 功能模块

| 模块 | 说明 |
| --- | --- |
| **首页控制台** | 立即检测 / 手动换 IP / 同步 Clash、当前 IP 与延迟卡片、断网自动守护滑块、4 列流量/本月使用/余额/到期日卡片、开机自启与 4 步配置指引（`Azure登录 › 绑定VM › 设置守护 › Clash节点`） |
| **CLI** | Azure CLI 检测与官方 64 位 MSI 一键安装/升级、浏览器与设备码授权（遇到 MFA 租户 `AADSTS50076` 自动识别租户 ID 并重试）、目标 VM 自动扫描绑定、闲置公网 IP 清理 |
| **连通** | 节点专用判定端口自动注入与 Google 204 探测配置、Azure 直连端口自动检测/向 Clash 一键注入与独立测通、直连基线自检与复检防抖参数 |
| **守护** | 断网自动换 IP 守护（与首页同步）、定时轮换 IP（`关闭 / 4H / 12H / 1D / 3D / 7D`）、冷却与每日上限、先删后建 / 先建后删换 IP 策略 |
| **费用** | 流量与账单状态、消费节奏与动态月预算详情、`1H / 4H / 12H / 1D / 3D` 更新周期、每月免费流量与起始日、公网 IP 与带宽账单明细、固定月费兜底值（USD）、官方余额页快捷入口 |
| **Clash** | Clash Verge Rev 目录与 Mihomo 命名管道识别、按 VM IP 自动匹配节点、同 IP 多协议节点联动更新、多配置同步、选择性断连与备用 HTTP 控制器配置 |
| **订阅** | 本机 Clash / iPhone Stash 分组、YAML 副本与节点多选、生成或重置订阅链接、手动推送及换 IP 后自动推送。[Cloudflare 部署](cloudflare-worker/README.md) |
| **关于** | AzureIP Guard 与 Azure CLI 双版本检查更新、作者首页 / 开源首页 / 爱发电 / 感谢微软、最近 10 条 IP 更换历史记录 |

---

## 下载与安装

前往 [Releases](https://github.com/zakee039/azureip/releases) 下载最新版本：

- **Windows 安装包（推荐）**：`AzureIP.Guard_0.2.3_x64-setup.exe`（当前用户免管理员安装，自动创建开始菜单与卸载项）
- **单文件绿色便携版**：`azureip-guard.exe`（免安装，拷到固定目录双击即可运行，支持应用内校验自更新）
- **完整性校验**：`SHA256SUMS.txt`

> **运行环境**：Windows 10 / 11（需 Microsoft Edge WebView2 Runtime，Windows 11 默认内置）。

---

## 快速上手

打开应用后，按首页底部 4 步指引依次完成（每完成一步自动置绿）：

1. **Azure 登录**：点击前往 `CLI` 页，一键安装 Azure CLI 后通过浏览器或设备码登录你的 Azure 账号；
2. **绑定 VM**：在 `CLI` 页扫描订阅内虚拟机并绑定目标 VM；
3. **设置守护**：前往 `守护` 页开启断网自动换 IP 守护或定时轮换周期；
4. **Clash 节点**：前往 `Clash` 页确认需要同步的节点名称，返回首页点「测试」确认连通即可。

---

## 本地开发与构建

```bash
npm install               # 安装前端依赖
npm run check             # TypeScript 类型检查
npm run dev               # 启动 Tauri 本地开发模式
npm run build:portable    # 仅编译绿色单文件 azureip-guard.exe
npm run build             # 同时构建绿色版与 Windows NSIS 安装包
```

Rust 单元测试：

```bash
cd src-tauri
cargo test
```

推送 `v*` 标签（如 `git tag v0.2.1 && git push origin v0.2.1`）或在 GitHub Actions 页面手动触发工作流，将自动构建并发布安装包、绿色单文件与 `SHA256SUMS.txt` 至 Releases。

---

## 链接与许可

- 作者首页：[https://zakee.fun](https://zakee.fun)
- 开源仓库：[https://github.com/zakee039/azureip](https://github.com/zakee039/azureip)
- 爱发电：[https://ifdian.net/a/zakee/plan](https://ifdian.net/a/zakee/plan)
- 开源协议：[MIT License](LICENSE)
