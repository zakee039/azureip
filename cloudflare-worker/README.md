# Cloudflare 订阅服务

在 AzureIP Guard 中填写自己的 Worker 地址。Worker 使用独立的 Admin Token 验证上传请求，把 AES-256-GCM 加密后的 YAML 和订阅 Token 哈希一起写入 KV。Clash 和 Stash 通过 HTTPS 获取可直接导入的 YAML。

## 部署

1. 在此目录复制 [wrangler.jsonc](wrangler.jsonc) 为 `wrangler.production.jsonc`。创建 KV 后，在副本中填写 namespace ID，并把 `subs.example.com` 换成部署账户管理的订阅域名。
   ```powershell
   npx wrangler login
   npx wrangler kv namespace create SUBS_KV --config wrangler.production.jsonc
   npx wrangler deploy --config wrangler.production.jsonc
   ```
2. 生成两个**独立**的 32 字节随机值，使用 Base64 编码。分别在提示时输入对应值，将 Admin Token 保存在密码管理器里。
   ```powershell
   node -e "const { randomBytes } = require('node:crypto'); for (const name of ['ADMIN_TOKEN', 'ENCRYPTION_KEY']) console.log(name, randomBytes(32).toString('base64'))"
   npx wrangler secret put ADMIN_TOKEN --config wrangler.production.jsonc
   npx wrangler secret put ENCRYPTION_KEY --config wrangler.production.jsonc
   ```
3. 在 AzureIP Guard 的「订阅 → 基本设置」保存 Worker 地址和同一枚 Admin Token，再运行连通性测试。到「分组设置」绑定 YAML、勾选节点并生成链接。应用使用 Windows DPAPI 保护本地凭据，导入的 YAML 副本位于 `%LOCALAPPDATA%\AzureIPGuard\subscriptions`。

## 刷新与重置链接

订阅响应设置 `Cache-Control: no-store`。Workers KV 采用最终一致性，异地边缘节点看到新 IP 或新 Token 可能需要约 60 秒或更久。Clash 和 Stash 仍按各自的刷新策略拉取。参见 [Workers KV 一致性](https://developers.cloudflare.com/kv/concepts/how-kv-works/)。

重置 Token 会重新发布该分组。复制的新链接在 KV 更新后生效，旧链接随后失效。更换 Worker 主机前可通过原 Worker 的管理 API 删除旧订阅数据。更换加密密钥后需重新推送所有已发布分组。
