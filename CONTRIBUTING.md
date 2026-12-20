# 贡献规范（XianYu-Music-Core）

本仓库是多端（Desktop / Mobile / Watch）共享的纯逻辑核心，改动会同时影响所有宿主。
提交前请确保以下命令全部通过（CI 同款门禁）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Gradle/宿主侧构建不在本仓库范围内；`xy-plugin-host` 是 workspace 成员，根目录的
`cargo test` / `cargo clippy` 会一并覆盖它。

## 代码风格

- **格式**：统一 `rustfmt`（配置见 `rustfmt.toml`：4 空格、`max_width = 100`、Unix 换行）。
  禁止手工保持 2 空格缩进或混用 CRLF/LF；提交前跑 `cargo fmt --all`。
- **Lint**：`Cargo.toml` 的 `[workspace.lints.clippy]` 仅放过存量纯风格类 lint（如
  `needless_range_loop`、`too_many_arguments`）；其余 warning 一律视为错误，由 CI 以
  `-D warnings` 拦截。新增 `#[allow(...)]` 必须写明原因：
  `#[allow(dead_code, reason = "...")]`。
- **占位/诊断代码**：不保留 `// 实现` 之类迁移占位注释；临时诊断测试不得进入
  `tests/`（要么写成带临时目录夹具的正式测试并 `#[ignore = "需要本地夹具"]`，要么放 `examples/`）。

## 错误处理

- 核心层错误统一为 `crate::error::CoreError`（即 `CommandError` 的别名，
  `{ code, message, detail? }` 结构，`Result<T, CoreError>`）；`xy-plugin-host`
  独立错误类型为 `xy_plugin_host::error::HostError`，核心边界经 `From` 自动接入。
- 新的错误分支优先使用带语义的构造：`CoreError::invalid_argument / not_found /
  unauthorized / network / timeout / unsupported / io`；`From<String>` 仅兼容既有
  文案错误（归为 `internal`）。
- 跨 FFI / Tauri 命令边界直接透传 `CoreError` 的序列化形态；未知错误码由
  `ErrorCode::from_lossy` 归并，自定义代码串不再原样透传。
- `CoreError` 实现 `Deref<Target = str>`（指向 `message`）与 `From<CoreError> for String`
  （仅取 `message`），方便调用方迁移与日志展示；新代码不要依赖 `Deref` 做错误匹配。
- 库代码禁止用 `unwrap()/expect()` 处理外部输入或网络/磁盘结果；仅允许用于
  已证明的不变量并写明 `expect("不变量说明")`。
- 公共 API 禁止以 `assert!` 做入参校验（panic 穿过 FFI 会杀进程），应返回 `Result`。

## 日志

- 库代码使用 `log` 门面（`log::warn!` / `log::info!` / `log::error!`），不再直接
  `eprintln!` / `println!`。宿主负责初始化 logger 与落盘策略。

## `unsafe` / FFI

- 每个 `unsafe {}`、`unsafe fn`、`unsafe impl` 必须配 `// SAFETY:` 注释，说明指针来源、
  有效期、线程安全前提或 FFI ABI 约定；`unsafe fn` 公开接口另写 `# Safety` 文档段。
- FFI 函数表、裸指针句柄类型收敛在对应模块内部，只暴露安全封装方法。
- 平台专有模块（`android_aaudio` / `ohos_audio` / `coreaudio`）修改后至少确认目标平台可编译，
  并在 PR 描述里说明验证方式。

## 出站 HTTP / SSRF

- 新增出站请求一律通过 `security::ssrf::outbound_client_builder(strict)` /
  `build_outbound_client(strict)` 构建客户端，禁止各自拼装
  `redirect` + `dns_resolver`，避免漏配防护：
  - **strict**：内容类出站（封面、歌词、壁纸、直链下载、流缓存、视频缓存），
    额外拒绝 RFC1918 / ULA / CGNAT 的域名解析结果；
  - **lenient**：插件 HTTP 桥、WebDAV/账号 API、播放源等需要兼容 VPN/TUN 与内网自建服务的场景。
- 异步入口在请求前调用 `validate_outbound_url_strict`（内容类）或
  `validate_outbound_url`（lenient）；置信任意的响应体内提取出的 URL 也必须重新校验。
- 排障逃生口：环境变量 `XY_SSRF_ALLOW_PRIVATE_DNS=1` 放开 strict 档私网限制；
  `set_ssrf_disabled(true)` 为最后手段，禁止在正式代码路径中常开。

## 路径与文件安全

- 任何来自 IPC / 插件 / 网络的名字在用于文件系统前过 `security::path_validator`：
  `validate_path` / `validate_path_in_dir` / `sanitize_filename_component`。
- 下载类写入使用「临时文件 → 校验/解密 → rename」模式，失败只清理临时文件，
  不破坏目标路径上的已有文件。
- 回收站槽位等 ID 统一走 `valid_slot` 一类白名单校验，禁止字符串直接拼路径。

## 命名与模块

- 生产代码一律英文 `snake_case` / `CamelCase`；单元测试允许中文描述性函数名
  （`src/lib.rs` 已 `#![cfg_attr(test, allow(non_snake_case))]`），但同一 `mod tests`
  内保持统一风格。
- 单文件不超过 800 行：超长模块按职责拆分到同目录兄弟文件，使用
  `#[path = "<name>_sub.rs"] mod sub; use sub::*; pub use sub::*;`（无公开 API 的子模块
  不写 `pub use`）；子模块以 `use super::*;` 复用父模块导入，私有项按需
  `pub(super)`。
- 公共模块在 `src/lib.rs` 中按字母序排列并附模块说明。
- 跨端共享的「判定/常量/哈希」保持单点实现，两端通过 fixtures 对齐，不复制粘贴逻辑。
- 重复工具（如 percent-decode、URL 编解码）必须收敛到单一公共函数。
- 平台专有代码（`android` / `ohos` / `ios`）应分别跑对应 target 的 `cargo check`
  验证（本机可使用已安装的 Rust targets + Android NDK clang 设置 `CC_*` /
  `BINDGEN_EXTRA_CLANG_ARGS` / `CLANG_PATH`）。

## 测试与 fixtures

- 单元测试放模块内 `#[cfg(test)] mod tests`；测试体量大（>200 行）时拆到同目录
  `<stem>_tests.rs` 并用 `#[cfg(test)] #[path = "<stem>_tests.rs"] mod tests;` 引用；
  跨模块/对外契约放 `tests/`。
- 任何测试都不得依赖固定绝对路径（如 `/tmp/xxx`）或未入库的大体积素材；需要外部
  夹具时 `#[ignore = "需要本地夹具：..."]` 并在注释中说明获取方式。
- fixtures 刷新走显式环境变量（仅生成器路径）：
  ```bash
  UPDATE_FIXTURES=1 cargo test --test core_fixtures
  UPDATE_FIXTURES=1 cargo test --test decision_fixtures
  UPDATE_FIXTURES=1 cargo test --test creds_localfirst_fixtures
  ```
  刷新后需同步拷贝到各端 fixture 目录（见各 fixture 的 `regenerate` 字段）。
- 修复缺陷时优先补一个会失败的最小回归测试，再改实现。

## 提交信息

沿用 Conventional Commits 风格（`feat(scope): ...` / `fix(scope): ...` / `test: ...`），
正文说明三端影响面（Desktop/Mobile/Watch）与是否需要同步 fixtures。
