# 弦予音乐 · 项目依赖关系与分层解耦

本文梳理工作区各仓库 / crate 的依赖关系、当前耦合问题与分层约束。目标：**上层依赖下层、
领域核心不反向依赖宿主、服务端不被迫拉入客户端重型依赖**。

## 1. 分层视图

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ L5 应用与运营层                                                              │
│  Desktop(Tauri/Vue)   Mobile(Flutter+FRB)   Watch(Flutter+FRB)   Website    │
│  Server(账号/社区服务)  Source-Server(音源解析)  Ops(私有运营)               │
└──────────────────────────────┬──────────────────────────────────────────────┘
                               │ 只调用下层公开 API
┌──────────────────────────────▼──────────────────────────────────────────────┐
│ L4 领域核心层 xianyu_core (default = full)                                   │
│  music(本地/在线)  cloud(网盘)  player  dlna  database  remote  statistics   │
│  toolbox  audio_convert  recognize  settings_*  …                            │
│  依赖：xy-net-guard + xy-plugin-host + 音频/SQLite/DLNA 重依赖               │
└──────────────────────────────┬──────────────────────────────────────────────┘
                               │
┌──────────────────────────────▼──────────────────────────────────────────────┐
│ L3 插件运行时层 xy-plugin-host                                                │
│  QuickJS 执行器 / host_shim.js / 插件 HTTP 桥 / Cookie·Storage 持久化         │
│  依赖：xy-net-guard（SSRF/出站安全）+ reqwest/tokio/rquickjs                  │
└──────────────────────────────┬──────────────────────────────────────────────┘
                               │
┌──────────────────────────────▼──────────────────────────────────────────────┐
│ L2 纯契约子集 xianyu_core (--no-default-features，供 Server 使用)             │
│  cloud::parser/types/http/lanzou   fallback_verify   mf_script              │
│  music::recommend/match_norm/sync_song_hash                                  │
│  plugins::error_patterns/format_rules   version   error                      │
│  依赖：serde/regex/reqwest/tokio/time/ed25519-dalek/xy-net-guard             │
│  不含：QuickJS、SQLite、音频解码、DLNA、axum、图片/标签等                    │
└──────────────────────────────┬──────────────────────────────────────────────┘
                               │
┌──────────────────────────────▼──────────────────────────────────────────────┐
│ L1 基础网络/安全层 xy-net-guard                                              │
│  SSRF 校验 / DNS pinning / DoH / outbound_client_builder / HostError         │
│  依赖：reqwest + tokio + serde_json（轻量，无 QuickJS）                      │
└─────────────────────────────────────────────────────────────────────────────┘
```

## 2. 仓库与 crate 依赖关系

| 仓库 / crate | 依赖 | 说明 |
| --- | --- | --- |
| `xy-net-guard` | reqwest / tokio / serde | L1 出站网络安全基础库；`xy-plugin-host` 与 `xianyu_core` 共享 |
| `xy-plugin-host` | `xy-net-guard` + rquickjs / reqwest / tokio | L3 插件运行时；`ssrf` / `error` 以兼容 re-export 保留旧路径 |
| `XianYu-Music-Core` | `xy-net-guard`；`full` feature 启用 `xy-plugin-host` 及重依赖 | L2 纯契约 + L4 领域核心；`default-features = false` 时只编译 L2 |
| `XianYu-Music-Source-Server` | `xianyu_core`（path，默认 full）+ `xy-plugin-host`（path） | L5 音源解析服务，需要 Core 在线模块 + QuickJS |
| `XianYu-Music-Server` | `xianyu_core`（git rev，`default-features = false`） | L5 账号/社区服务，只使用 L2 纯契约子集 |
| `XianYu-Music-Desktop/src-tauri` | `xianyu_core`（submodule path） | L5 Tauri 宿主；仍保留部分自研模块（见问题 4） |
| `XianYu-Music-Mobile/rust` | `xianyu_core`（submodule path） | L5 FRB 薄壳 |
| `XianYu-Music-Watch/rust` | `xianyu_core`（submodule path） | L5 FRB 薄壳 |
| `XianYu-Music-Mobile` / `Watch` (Dart) | `liquid_droplet_glass`（仅 Mobile path） | UI 包；Dart 层 `secure_store` / `link_crypto` 仍各自复制 |
| `XianYu-Music-Website` | 静态站点，无仓库内代码依赖 | 通过 HTTP 调 Server 公共接口 |
| `XianYu-Music-Ops` | 无代码依赖（私有运营文档/模板） | 官方发布、定价、权益设计 |

### 依赖方向规则

1. 只允许 L5 → L4 → L3/L2 → L1 单向依赖
2. `xianyu_core` 的纯契约模块不得引用 `player` / `database` / `remote` / `toolbox` 等 full 模块
3. 服务端（Server）不依赖 QuickJS / 音频解码 / DLNA / SQLite 等客户端能力
4. 插件运行时与网络出站安全解耦，任何需要 SSRF 防护的模块只依赖 `xy-net-guard`
5. 宿主壳不复制核心逻辑，只做平台适配（Tauri command / FRB API / UI）

## 3. 本次已完成的解耦

1. **抽出 `xy-net-guard` 基础 crate**
   - `ssrf.rs` / `ssrf_tests.rs` / `error.rs` 从 `xy-plugin-host` 下沉
   - `xy-plugin-host` 与 `xianyu_core` 通过兼容 re-export 保持原路径不变
   - 不再为了 SSRF 防护而被迫编译 QuickJS

2. **Core 增加 `full` / 纯契约子集分层**
   - `default = ["full"]`：客户端与 Source-Server 行为不变
   - `--no-default-features`：只编译 Server 所需纯契约模块（cloud::parser/lanzou、fallback_verify、mf_script、music::recommend/sync_song_hash、plugins::error_patterns/format_rules、version 等）
   - 重依赖（rquickjs 不再直接依赖、rusqlite、symphonia、image、axum、lofty/id3、rubato 等）全部归入 `full` feature
   - `plugins/mod.rs` 拆出 `plugins/full.rs`，纯规则模块始终可用
   - `music/mod.rs` / `cloud/mod.rs` 子模块按 feature 裁剪
   - `error.rs` 的 `rusqlite::Error` 转换归入 `full`

3. **Server 改为轻量依赖**
   - `Cargo.toml` 使用 `default-features = false`
   - 本地验证：Server 编译不再拉入 QuickJS / SQLite / 音频解码 / DLNA / Core 的 axum 等依赖

## 4. 仍存在的问题与后续路线

| 优先级 | 问题 | 建议 |
| --- | --- | --- |
| P0 | Desktop 仍保留独立 `plugin_host`（约 2800 行 QuickJS 实现）和 TS 侧 LX/baka 引擎，与 `xy-plugin-host`/Core 规则存在漂移风险 | 逐步把 Desktop `plugin_host` 收敛到 `xy-plugin-host`；TS 侧仅保留 UI 编排，规则/判定统一调 Core |
| P0 | Source-Server 通过 `../../XianYu-Music-Core` 相对路径依赖兄弟仓库，独立 clone 无法构建；且许可证标注为 `LicenseRef-XianYu-Proprietary` 与 Core XSAL 不一致 | 改为 git pinned rev 或 submodule；统一许可证/商业授权声明 |
| P1 | Core 内部领域交叉：`music ↔ player`（qmc2/dsd_dop）、`music ↔ remote`、`cloud → music`、`database → music`、`statistics → music/database`、`toolbox → player/music` | 抽出 `audio_format`（QMC/DSD/标签解析）、`media_cache` trait、`metadata` 基础模块；数据库迁移不直接调 `music::library` |
| P1 | 插件/在线源未单独 feature 化，无法产出“商店干净版”（仅本地/云盘） | 增加 `online_sources`、`plugin_runtime`、`dlna`、`audio_convert` 等细粒度 feature，官方商店 CI 关闭在线源与插件 |
| P1 | 依赖版本漂移：Server axum 0.7 / tower-http 0.5，Core/Desktop/Source-Server axum 0.8；Desktop reqwest native-tls vs Core rustls | 统一 axum/tower-http/reqwest 主版本与 TLS 特性，减少重复编译 |
| P2 | Mobile/Watch Rust 壳 `[lib] name = "xianyu_core"` 与依赖 crate 同名；Dart 层 `secure_store`/`link_crypto` 等重复 | 壳库改名（产物名用构建配置保持 `libxianyu_core.so`）；抽出共享 Dart 包 |
| P2 | Desktop `src-tauri/src` 中仍存在大量业务模块（player/cloud/music 等），部分为 Core shim、部分为桌面专属实现 | 明确 shim 清单与桌面专属边界，禁止新增共享逻辑副本 |

## 5. 验证命令

```bash
# Core 默认 full（客户端 / Source-Server 行为）
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Core 纯契约子集（Server 使用）
cargo check -p xianyu_core --no-default-features

# Server 使用纯契约子集（需先推送 Core 或本地 path 验证）
cargo check --manifest-path ../XianYu-Music-Server/server/Cargo.toml --bin server
```
