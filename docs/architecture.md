# XianYu-Music-Core 模块分层与依赖约束

本文档梳理 `xianyu_core` 的模块依赖关系。目标：**依赖只能从上层指向下层，任意两个模块之间不允许出现环**。
约束由集成测试 `tests/architecture_layers.rs` 自动检查。

## 分层

| 层 | 模块 | 职责 |
| --- | --- | --- |
| L0 | `error` | `CoreError` / 错误码，全 crate 最底层 |
| L1 | `security`, `validation`, `version`, `build_info`, `filename_meta`, `text_encoding`, `host_crypto`, `fallback_verify`, `s2t`, `leaderboard`, `link_protocol`, `mf_script`, `rebind_match`, `audio_codec`, `audio_convert`, `custom_fonts`, `sync`, `settings_sync`, `control_channel`, `plugin_host`, `trial` | 纯算法、纯协议、安全校验、底层编解码与平台壳 |
| L2 | `http`, `database`, `remote`, `dlna`, `recognize` | 通用出站 HTTP、SQLite / schema / 迁移、远端存储（WebDAV / 缓存）、DLNA、识别流程 |
| L3 | `cloud`, `settings_store` | 网盘 provider / 登录 / 分享解析；设置 KV 存储 |
| L4 | `music` | 音乐库领域：扫描、标签、歌词、歌单、播放源解析、云盘元数据探测（`music::cloud_meta`）、远端库扫描（`music::remote_scanner`） |
| L5 | `player`, `plugins`, `statistics` | 播放器落地、插件运行时规则、统计报表；可依赖 L4 及以下 |
| L6 | `toolbox` | 面向应用的工具能力编排（下载、重命名、QMC 解密、扫描入口）；可依赖 L5 及以下 |

依赖方向：`L6 → L5 → L4 → L3 → L2 → L1 → L0`（下层不得反向依赖上层）。

## 已解耦的历史环与反向依赖

- **`cloud ↔ music`**：`cloud::cloud_meta` 迁入 `music::cloud_meta`，云盘模块不再依赖音乐库标签/封面实现。
- **`remote ↔ music`**：`remote::scanner` 迁入 `music::remote_scanner`；`remote` 只保留缓存、仓库、WebDAV 存储。
- **`music ↔ player`**：`player::qmc2` / `player::dsd_dop` 下沉为 `crate::audio_codec`；`player` 保留 `pub use` 兼容旧路径。
- **`database → music / settings_store`**：
  - `repair_gbk_tag_mojibake` 迁入 `database::repair`；
  - Latin-1/GBK 文本自愈下沉为 `text_encoding::repair_latin1_mojibake`；
  - `ensure_settings_kv_schema` 归入 `database::schema`，`settings_store` 仅做兼容 re-export。
- **`remote → cloud`**：通用 HTTP 封装从 `cloud::http` 提升为顶层 `crate::http`；`cloud` 保留 `pub use crate::http` 兼容路径。
- 外部客户端调用路径同步更新：
  - `xianyu_core::remote::scanner` → `xianyu_core::music::remote_scanner`
  - `xianyu_core::cloud::cloud_meta` → `xianyu_core::music::cloud_meta`

## 子模块结构

- `cloud/providers/*`：每盘一个业务实现文件；
- `cloud/login/*`：每盘一个登录状态机文件 + `common` / `gate` / `request`；
- `music/cloud_meta.rs`、`music/remote_scanner.rs`：属于音乐域的上层能力；
- `audio_codec/*`：QMC2、DSD 容器探测等无状态底层工具。

## 当前允许的单向依赖示例

- `music → remote / http / audio_codec / security / error`
- `player → music / database / remote / audio_codec / security / error`
- `plugins → music / version / security / error`
- `statistics → music / database / error`
- `toolbox → player / music / security / error`

若新增跨模块引用，请确认方向向下，并运行 `cargo test --test architecture_layers`。

## 能力 feature 与预设

`xianyu_core` 保持单 crate 模块化单体，通过 Cargo feature 按消费端裁剪：

- `default = ["full"]` 保持向后兼容；`full = ["client", "control_channel", "convolution_ir"]`。
- 能力轴（可叠加、只向下依赖）：`music_base`、`music_tags`、`music_library`、`music_lyrics`、`music_online`；`audio_codec`、`audio_convert`、`player`、`toolbox`；听歌识曲 `recognize`；`database`、`statistics`、`remote`、`settings_store`、`sqlite`；`cloud_drive`、`host_crypto`、`dlna`、`control_channel`、`convolution_ir`、`plugin_runtime`、`client_extras`、`s2t`、`text_encoding`、`filename_meta`。
- 预设（消费端只选预设，不手拼能力）：

| 预设 | 适用端 | 能力范围 |
| --- | --- | --- |
| `contract` | Server（`default-features = false` 等价） | 纯契约：错误/HTTP/安全/兜底验签/脚本解析/推荐/版本等，无重依赖 |
| `source_server` | Source-Server | 在线音源（LX 搜索/榜单/直链解析）+ 网盘解析 + 平台加密 + 识曲，不含播放器/数据库/曲库/歌词/插件 |
| `watch` | Watch | 客户端能力去掉音频转码、桌面远控与客户端杂项 |
| `store` | 商店干净版 | 客户端能力去掉在线音源与插件运行时 |
| `client` | Mobile | 客户端通用能力，不含桌面远控通道与卷积混响 IR（卷积预设回退算法混响） |
| `full` | Desktop / 测试基线 | 全部能力（`client` + `control_channel` + `convolution_ir`） |

新增模块或跨模块引用时，必须同步在 `Cargo.toml` 声明能力归属与 feature 蕴含；
`tests/feature_closure.rs` 会检查模块声明的 feature 门控、模块间引用的闭包覆盖，
以及 `full` / `client` 对全部能力的覆盖。CI 另有预设矩阵（编译 + `cargo tree -e features` 依赖闭包断言）。
