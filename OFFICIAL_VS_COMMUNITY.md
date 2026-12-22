# 官方构建与社区构建（源码可见）

本项目采用 **source-available（源码可见）** 许可（XSAL 1.2）：源码公开，但商业运营、
应用商店上架、官方服务与品牌标识由官方保留；社区可以在许可范围内自行编译、自部署和
小范围非商业分发（累计不超过 500 人，详见 `LICENSE`）。

## 1. 构建渠道

客户端在编译期确定构建渠道，并随账号服务请求发送：

| 构建渠道 | 触发方式 | `X-XY-Channel` | 默认账号服务器 | 默认 API 密钥 |
| --- | --- | --- | --- | --- |
| 官方构建 | CI 注入 `XY_BUILD_CHANNEL=official` | `official` | `https://api.xianyumusic.cn/api` | 编译期注入 `XY_OFFICIAL_API_SECRET` |
| 社区构建 | 源码默认，无需任何环境变量 | `community` | 空（用户自行填写自部署地址） | 空（用户填写服务端 `api_secret`） |

请求头：

- `X-XY-Channel`：`official` / `community`
- `X-XY-Build-Id`：`<版本>+<commit>`（公开构建信息，不是密钥，也不用于认证）

服务端 `ALLOWED_CLIENT_CHANNELS` 决定允许哪些渠道接入（详见 Server 仓库
`docs/CLIENT_CHANNEL_POLICY.md`）。**该机制用于官方服务器隔离社区自编译客户端与防误连，
不是密码学认证**：源码公开意味着内置值都可被提取或修改，真正的商业化依靠
商店购买校验 + 账号权益绑定。

## 2. 官方构建环境变量

| 变量 | 说明 |
| --- | --- |
| `XY_BUILD_CHANNEL=official` | 标记官方渠道；未设置或其它值均按 `community` 处理 |
| `XY_OFFICIAL_API_SECRET` | 官方账号服务器当前 `API_SECRET`；**只放在 CI Secret，禁止入 Git** |
| `XY_BUILD_COMMIT` | 可选，构建 commit（默认 `unknown`） |

- 桌面端：`.github/workflows/release.yml` 已注入上述变量，发布前校验 Secret 非空。
- 移动端 / Watch：在构建命令前设置环境变量即可（Gradle/Flutter 钩子会把环境传给 Cargo）：

```powershell
$env:XY_BUILD_CHANNEL = "official"
$env:XY_OFFICIAL_API_SECRET = "<official api secret>"
$env:XY_BUILD_COMMIT = (git rev-parse --short HEAD)
flutter build apk --release   # 或 flutter build hap / build ios
```

> 本地开发、CI 常规测试与社区用户构建 **不要** 设置 `XY_BUILD_CHANNEL=official`，
> 否则会把自编译客户端标记为官方构建。

## 3. 自部署（社区）配置

服务端默认允许 `official,community,legacy`，开箱即用；请务必设置强随机
`API_SECRET` 与 `JWT_SECRET`（例如 `openssl rand -hex 32`），并修改默认后台账号密码。
客户端在「账号设置」中填写：

- 服务器地址：`https://<your-domain>/api`
- API 密钥：与服务端 `API_SECRET` 一致

## 4. 官方服务器部署建议

`ALLOWED_CLIENT_CHANNELS` 收紧步骤：

1. **灰度观察**：`official,community,legacy`（先上线带渠道头的新版官方客户端）
2. **过渡期**：`official,legacy`（旧版官方客户端无头仍可用，社区构建被拒）
3. **完全隔离**：`official`（旧客户端全量升级后）

拒绝响应为 HTTP 403 + `data.error = "client_channel_rejected"`。官网/TV 编辑器/后台
直接调用的公共 action（`share_download`、`get_deploy_doc`、`generate_tv_login_code`、
`poll_tv_login_status`、`get_site_logo`）不受渠道闸门限制。

## 5. 密钥轮换清单（源码公开后必须处理）

以下值一旦在公开仓库、历史提交、构建产物或 `.cargo/config.toml` 中出现过，均视为已泄露：

- [ ] 服务端 `API_SECRET`（同步更新官方客户端 `XY_OFFICIAL_API_SECRET`；过渡期可配置
      `API_SECRET_PREVIOUS`，全量升级后移除）
- [ ] 服务端 `JWT_SECRET`
- [ ] 后台默认账号 `admin/adminadmin`（改为独立强密码）
- [ ] 百度网盘 OAuth `XIANYU_BAIDU_APPKEY` / `XIANYU_BAIDU_APPSECRET`
- [ ] `QQ_APP_KEY`、`THUNDER_CLIENT_SECRET`
- [ ] 邮箱 SMTP 密码、`CAPTCHA_SECRET`、`TURNSTILE_SECRET`、`HCAPTCHA_SECRET`
- [ ] 兜底/内测签名私钥与 `FALLBACK_SIGNER_TOKEN`
- [ ] 桌面/移动端代码签名证书与商店密钥（若曾进入仓库或构建日志）
- [ ] 清理本机 `Desktop/src-tauri/.cargo/config.toml`、`Server/server/config.json`
      等含密钥文件，改用 CI Secret / 环境变量注入
