<p align="center">
  <img src="src/assets/icon.png" alt="AzureIP Guard" width="96" height="96" />
</p>

<h1 align="center">AzureIP Guard</h1>

<p align="center">
  轻量级 Windows Azure 公网 IP 自动检测、更换与 Clash Verge Rev 同步启动器（Tauri 2 + Rust + TypeScript）
</p>

<p align="center">
  <a href="https://github.com/zakee039/azureip/releases">下载 Releases</a>
</p>

---

## 主要特性

- **极低后台内存占用**：关闭主窗口即销毁 WebView，仅保留系统托盘与 Rust 看门狗后台线程；支持 `--background` 静默开机自启与一键创建桌面快捷方式。
- **Azure CLI 一体化模块**：自动检测 `az` 路径与版本、一键经直连通道下载安装微软官方 64 位 MSI、支持浏览器与设备码登录、多订阅切换与目标 VM 扫描绑定。
- **连通性双通道配置**：独立配置本地代理端口与 Azure 直连端口（默认 `http://127.0.0.1:7889`），均支持一键测通；所有 `az` 命令与基线自检走直连端口，避免代理异常时被 TUN 规则阻断。
- **灵活换 IP 与定时轮换守护**：支持断网触发守护（`1/2/5/10/30 分`）与定时无条件轮换（`4H/12H/1D/3D/7D`）；默认采用「先删后建」策略（解绑 $\to$ 立刻删除释放旧公网 IP $\to$ 按原区域/SKU/可用区新建并绑定新 IP），内置孤儿公网 IP 清理与每日熔断保护。
- **Clash Verge Rev 无感同步与热重载**：支持经服务模式命名管道（`verge-mihomo-production-*`）直测指定节点访问 Google `generate_204`，原地更新节点 `server` 字段（不生成 `.bak` 备份），通过命名管道 `payload` 热重载立即生效并仅断开旧节点连接。
- **流量、费用、真实余额与双检查更新**：
  - 实时通过 Azure Monitor 拉取 VM 本周期出站流量并对比每月免费 100G 额度；
  - 自动查询 Azure 账单原生币种消费、`credits/balanceSummary` 实时剩余余额与到期日，并按微软当月官方汇率折算固定月费（如 Standard 静态 IP），支持 `1H / 4H / 12H / 1D / 3D` 定时刷新；
  - 底部一键并行检查 AzureIP Guard 与 Azure CLI 更新，校验 `SHA256SUMS.txt` 后自动覆盖重启。

## 安装与使用

前往 [Releases](https://github.com/zakee039/azureip/releases) 下载：
- **安装包版**：`AzureIP.Guard_0.1.2_x64-setup.exe`（当前用户免管理员安装，自动创建开始菜单与卸载项）；
- **绿色便携版**：`azureip-guard.exe`（单文件免安装，拷到固定目录双击即可运行）。

> **运行前提**：Windows 10/11（需 Microsoft Edge WebView2 Runtime，Win11 默认内置）。

## 本地开发与构建

```bash
npm install               # 安装前端依赖
npm run check             # TypeScript 类型检查
npm run dev               # 启动 Tauri 本地开发模式
npm run build:portable    # 仅编译绿色单文件 azureip-guard.exe
npm run build             # 同时构建绿色版与 Windows NSIS 安装包
```

推送 `v*` 标签（如 `git tag v0.1.0 && git push origin v0.1.0`）或在 Actions 页面手动触发工作流，将自动编译并发布安装包、绿色版与 `SHA256SUMS.txt` 至 GitHub Releases。
