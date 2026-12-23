//! QuickJS 插件宿主引擎（移动端移植）
//!
//! 每个插件独占自己的 OS 执行线程（64MB 原生栈）+ current_thread tokio runtime
//! + AsyncRuntime + AsyncContext（完全隔离），
//! 通过 host_shim.js 复刻浏览器环境，原生桥（__xyNative*）提供：
//!   - HTTP（reqwest，含 Cookie 注入/捕获）
//!   - Cookie / Storage（PluginStore 持久化）
//!   - zlib inflate/deflate（flate2）
//!   - 文本解码（encoding_rs，TextDecoder 全编码标签支持）
//!   - 随机字节 / 日志 / 延时
//!
//! 超时双保险：每个插件线程各自注册 interrupt handler 打断同步死循环；外层
//! tokio timeout 兜底挂起的原生 future（触发后销毁实例并回收该插件线程）。
//!
//! 结果协议（与 host_shim.js 的 __xyOk/__xyErr 对齐）：
//!   {"ok":true,"data":...} / {"ok":false,"error":"..."}

use crate::error::HostError;
mod http;
mod store;

#[path = "bridges.rs"]
mod bridges;
use bridges::*;
#[path = "loader.rs"]
mod loader;
#[path = "worker.rs"]
mod worker;
use worker::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::{engine::general_purpose, Engine as _};
use rquickjs::function::{Async, This};
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Exception, FromJs, Function,
    Promise, Value,
};
use tokio::sync::Mutex as AsyncMutex;

pub use http::{HttpBridge, HttpClientFactory};
pub use store::{CookieEntry, PluginStore};

pub const HOST_SHIM_JS: &str = include_str!("host_shim.js");
pub const PACKAGES_BUNDLE_JS: &str = include_str!("packages_bundle.js");

const MEMORY_LIMIT: usize = 256 * 1024 * 1024;
// JS 层栈上限必须显著小于每插件执行线程的原生栈（PLUGIN_THREAD_STACK）。QuickJS
// 按「执行线程栈顶 - 上限」判定超限：若上限 ≥ 线程实际可用原生栈，栈检查
// 永远来不及触发，深递归脚本（如 jsjiami 混淆 VM 的初始化解密链）会打穿 OS
// 守护页导致整个 App 原生崩溃（HelloWorld 插件更新即崩客户端的根因）。
// 注意：rquickjs 0.12 的 set_max_stack_size 会把 >16MiB 的值静默视为 0
// （完全关闭栈检查），因此这里必须取 16MiB 且不可再调大。
// 插件执行线程原生栈为 64MB（见 worker.rs），16MiB 上限有足够安全余量。
const MAX_STACK_SIZE: usize = 16 * 1024 * 1024;
const LOAD_TIMEOUT_MS: u64 = 30_000;
const MAX_LOG_ENTRIES: usize = 2000;

/// 调用/加载结束后的「空闲中断窗口」：期间插件后台任务（LX 自调
/// checkUpdate、setTimeout 链等）仍可运行，但超过该窗口后 interrupt handler
/// 会掐断仍在执行的 JS，防止单个插件的后台死循环长期霸占自己的线程
/// （call 结束把 deadline 清 0 的旧语义等于后台无任何中断保护）。
/// 取 60s：后台收尾/自报更新通常秒级完成，同时把最坏阻塞窗口压到可接受范围。
const IDLE_DEADLINE_MS: i64 = 60_000;

/// 销毁时等待插件线程在自身线程上释放 QuickJS 资源（ctx/runtime）的预算。
const DROP_LIVE_TIMEOUT: Duration = Duration::from_secs(5);
/// 发出停止信号后等待插件线程退出并 join 的预算；超时则脱离线程，不阻塞宿主。
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// 插件线程持有的 QuickJS 运行时与上下文（所有访问都经 PluginWorker 路由到
/// 所属线程执行；二者在 destroy 时被送回该线程 drop）。
struct LiveRuntime {
    // 字段顺序不可调换：parallel 模式下 ctx 析构会把指针送入 runtime 的 drop
    // 通道，必须先释放 ctx 再由 runtime Drop 统一释放。
    ctx: AsyncContext,
    #[allow(
        dead_code,
        reason = "仅用于持有 runtime 句柄至实例销毁（并在 LX 加载时 clone 驱动）；字段 drop 顺序参与释放语义"
    )]
    runtime: AsyncRuntime,
}

/// 实例生命周期状态：`live` 与 `destroyed`/deadline 更新共用同一把锁，
/// 避免卸载与调用并发时调用方把已置过期的 deadline 又改回新的超时窗口。
struct InstanceState {
    live: Option<LiveRuntime>,
    destroyed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluginKind {
    MusicFree,
    Lx,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineLog {
    pub level: String,
    pub message: String,
    pub call_id: u64,
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EngineLoadResult {
    pub ok: bool,
    pub error: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub logs: Vec<EngineLog>,
    /// LX 插件自报更新（updateAlert）待处理载荷，非空时随结果送达前端。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lx_update_alerts: Option<Vec<serde_json::Value>>,
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EngineCallResult {
    pub ok: bool,
    pub error: Option<String>,
    pub data: Option<serde_json::Value>,
    pub logs: Vec<EngineLog>,
    /// LX 插件自报更新（updateAlert）待处理载荷，非空时随结果送达前端。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lx_update_alerts: Option<Vec<serde_json::Value>>,
}

pub struct PluginInstance {
    #[allow(dead_code, reason = "跨端兼容/保留接口：供宿主薄壳或后续功能使用")]
    pub id: String,
    pub kind: PluginKind,
    #[allow(dead_code, reason = "跨端兼容/保留接口：供宿主薄壳或后续功能使用")]
    pub metadata: serde_json::Value,
    state: StdMutex<InstanceState>,
    /// 该插件独占的执行线程（独立 runtime/线程栈）。
    worker: Arc<PluginWorker>,
    deadline_ms: Arc<AtomicI64>,
    call_seq: Arc<AtomicU64>,
    current_call: Arc<AtomicU64>,
    logs: Arc<StdMutex<Vec<EngineLog>>>,
    call_lock: AsyncMutex<()>,
}

impl Drop for PluginInstance {
    fn drop(&mut self) {
        let live = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live
            .take();
        if let Some(live) = live {
            self.worker.drop_on_worker_thread(live);
        }
    }
}

pub struct PluginEngine {
    http: Arc<HttpBridge>,
    store: Arc<PluginStore>,
    instances: AsyncMutex<HashMap<String, Arc<PluginInstance>>>,
    /// LX 插件自报更新待处理队列（桥写入，load/call 结果取走送达前端）。
    pending_lx_alerts: Arc<StdMutex<Vec<serde_json::Value>>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn json_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn take_logs(logs: &Arc<StdMutex<Vec<EngineLog>>>, call_id: u64) -> Vec<EngineLog> {
    let mut guard = logs.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    guard.retain(|entry| {
        if entry.call_id == call_id {
            out.push(entry.clone());
            false
        } else {
            true
        }
    });
    out
}

fn load_err(error: String) -> EngineLoadResult {
    EngineLoadResult {
        ok: false,
        error: Some(error),
        metadata: None,
        logs: Vec::new(),
        lx_update_alerts: None,
    }
}

fn call_err(error: String, logs: Vec<EngineLog>) -> EngineCallResult {
    EngineCallResult {
        ok: false,
        error: Some(error),
        data: None,
        logs,
        lx_update_alerts: None,
    }
}

/// 停止插件线程并在预算内 join；超时则记录告警并脱离线程（不阻塞宿主）。
async fn stop_worker(plugin_id: &str, worker: &Arc<PluginWorker>) {
    if !worker.stop_and_join(WORKER_STOP_TIMEOUT).await {
        log::warn!(
            "[plugin_host] 插件线程 {}s 内未退出（已脱离，稍后自行回收）：{}",
            WORKER_STOP_TIMEOUT.as_secs(),
            plugin_id
        );
    }
}

impl PluginEngine {
    pub fn new(store_path: Option<std::path::PathBuf>) -> Self {
        Self::with_http_factory(store_path, None)
    }

    /// 构造插件引擎并允许宿主注入自定义 HTTP 客户端工厂
    /// （桌面端用它接入系统代理，同时仍由调用方复用 SSRF/DNS pinning 策略）。
    pub fn with_http_factory(
        store_path: Option<std::path::PathBuf>,
        client_factory: Option<HttpClientFactory>,
    ) -> Self {
        let store = Arc::new(PluginStore::load(store_path));
        let http = Arc::new(HttpBridge::with_factory(store.clone(), client_factory));
        Self {
            http,
            store,
            instances: AsyncMutex::new(HashMap::new()),
            pending_lx_alerts: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    pub fn store(&self) -> &Arc<PluginStore> {
        &self.store
    }

    /// 代理配置变化后清空插件 HTTP client 缓存
    pub fn clear_http_clients(&self) {
        self.http.clear_clients();
    }

    /// 兜底模块宿主复用同一 HttpBridge（SSRF 防护与 Cookie 存储共享）。
    pub fn http_bridge(&self) -> Arc<HttpBridge> {
        self.http.clone()
    }

    /// 取走并清空待送达的 LX 自报更新载荷（无则返回 None）。
    fn drain_pending_lx_alerts(&self) -> Option<Vec<serde_json::Value>> {
        let mut guard = self
            .pending_lx_alerts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut *guard))
        }
    }

    /// 停止并释放一个已移除的插件实例：
    /// 1. 状态锁内置 destroyed + 过期 deadline 掐断在跑 JS（并阻止迟到调用写 deadline）；
    /// 2. 把 LiveRuntime 送回该插件自己的线程 drop（ctx 先于 runtime）；
    /// 3. 停止该插件线程的 runtime 并等待线程退出/join（超时则脱离，不阻塞宿主）。
    /// 不等待 call_lock：在途调用由线程停止/任务回收直接取消，避免挂起调用拖死卸载。
    async fn shutdown_instance(&self, inst: &Arc<PluginInstance>) {
        let live = {
            let mut state = inst.state.lock().unwrap_or_else(|e| e.into_inner());
            state.destroyed = true;
            inst.deadline_ms.store(1, Ordering::Relaxed);
            state.live.take()
        };
        if let Some(live) = live {
            let worker = inst.worker.clone();
            let drop_ok = tokio::time::timeout(
                DROP_LIVE_TIMEOUT,
                worker.run(async move {
                    drop(live);
                }),
            )
            .await;
            if drop_ok.is_err() {
                log::warn!(
                    "[plugin_host] 插件线程 {}s 内未完成首轮清理，继续停止线程：{}",
                    DROP_LIVE_TIMEOUT.as_secs(),
                    inst.id
                );
            }
        }
        stop_worker(&inst.id, &inst.worker).await;
    }

    async fn destroy(&self, plugin_id: &str) {
        if let Some(inst) = self.instances.lock().await.remove(plugin_id) {
            self.shutdown_instance(&inst).await;
        }
    }

    /// 只销毁与 `inst` 相同的实例：调用超时收尾时若插件已被重载成新实例，
    /// 不能误删同 id 的新实例。
    async fn destroy_matching(&self, plugin_id: &str, inst: &Arc<PluginInstance>) {
        let removed = {
            let mut instances = self.instances.lock().await;
            if instances
                .get(plugin_id)
                .is_some_and(|current| Arc::ptr_eq(current, inst))
            {
                instances.remove(plugin_id)
            } else {
                None
            }
        };
        if let Some(removed) = removed {
            self.shutdown_instance(&removed).await;
        }
    }
}

impl PluginEngine {
    pub async fn call(
        &self,
        plugin_id: &str,
        method: &str,
        args_json: &str,
        user_vars_json: Option<&str>,
        timeout_ms: u64,
    ) -> EngineCallResult {
        let instance = {
            let instances = self.instances.lock().await;
            match instances.get(plugin_id) {
                Some(i) => i.clone(),
                None => return call_err(format!("插件实例不存在: {}", plugin_id), Vec::new()),
            }
        };

        // 同插件调用串行：日志按 call_id 归属 + 避免插件内部状态被并发覆盖
        let guard = instance.call_lock.lock().await;
        let timeout_ms = if timeout_ms == 0 { 30_000 } else { timeout_ms };
        let (ctx, call_id) = {
            let state = instance.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.destroyed {
                return call_err(format!("插件实例已卸载: {}", plugin_id), Vec::new());
            }
            let ctx = match state.live.as_ref() {
                Some(l) => l.ctx.clone(),
                None => {
                    return call_err(format!("插件实例资源已释放: {}", plugin_id), Vec::new());
                }
            };
            let call_id = instance.call_seq.fetch_add(1, Ordering::Relaxed) + 1;
            instance.current_call.store(call_id, Ordering::Relaxed);
            instance
                .deadline_ms
                .store(now_ms() + timeout_ms as i64, Ordering::Relaxed);
            (ctx, call_id)
        };

        let method_owned = method.to_string();
        let args_owned = args_json.to_string();
        let user_vars_owned = user_vars_json.map(|s| s.to_string());
        let kind = instance.kind;
        let worker = instance.worker.clone();

        // JS 驱动路由到该插件独占线程（独立 runtime/64MB 栈）。
        // WithFuture 借用 ctx，须在 'static async 块内持有 ctx 本体再驱动。
        // 层级：timeout(Elapsed) → worker.run(桥接错误) → JS 执行 Result<String,HostError>。
        let outcome = tokio::time::timeout(
            Duration::from_millis(timeout_ms + 2000),
            worker.run(async move {
                ctx.async_with(async |ctx| -> Result<String, HostError> {
                    let globals = ctx.globals();
                    let inner: rquickjs::Result<Promise> = (|| {
                        match kind {
                            PluginKind::MusicFree => {
                                if let Some(vars) = &user_vars_owned {
                                    let set_vars: Function = globals.get("__xySetUserVars")?;
                                    set_vars.call::<_, ()>((vars.as_str(),))?;
                                }
                                let call_fn: Function = globals.get("__xyCallMusicFree")?;
                                Ok(call_fn.call((method_owned.as_str(), args_owned.as_str()))?)
                            }
                            PluginKind::Lx => {
                                // LX: method 固定为 request，参数取 args[0]
                                let data_json = extract_first_arg(&args_owned);
                                let call_fn: Function = globals.get("__xyLxRequest")?;
                                Ok(call_fn.call((data_json.as_str(),))?)
                            }
                        }
                    })();
                    let promise = match inner {
                        Ok(p) => p,
                        Err(e) => return Err(HostError::from(engine_error_message(&ctx, &e))),
                    };
                    let chained = match chain_result_serialization(&globals, promise) {
                        Ok(p) => p,
                        Err(e) => return Err(HostError::from(engine_error_message(&ctx, &e))),
                    };
                    promise_to_json(&ctx, chained)
                        .await
                        .map_err(|e| HostError::from(engine_error_message(&ctx, &e)))
                })
                .await
                .map_err(|e| HostError::from(e.to_string()))
                .and_then(|r| r)
            }),
        )
        .await;

        // 调用结束转入空闲中断窗口；若外层超时或实例正被销毁则立即置过期 deadline。
        // 与 shutdown_instance 共用 state 锁，保证并发卸载后不会被这里改回新窗口。
        let timed_out = outcome.is_err();
        {
            let mut state = instance.state.lock().unwrap_or_else(|e| e.into_inner());
            if timed_out {
                state.destroyed = true;
            }
            if timed_out || state.destroyed {
                instance.deadline_ms.store(1, Ordering::Relaxed);
            } else {
                instance
                    .deadline_ms
                    .store(now_ms() + IDLE_DEADLINE_MS, Ordering::Relaxed);
            }
        }
        instance.current_call.store(0, Ordering::Relaxed);

        let logs = take_logs(&instance.logs, call_id);
        // 先释放 call_lock，避免与超时路径的销毁/重载互相等待
        drop(guard);

        if timed_out {
            // 外层超时：插件线程上的 JS 仍可能持有 ctx 在跑，置过期 deadline 让
            // 中断处理器尽快掐断；实例 JS 状态未知，销毁重建（仅销毁本实例）
            self.destroy_matching(plugin_id, &instance).await;
            return call_err(format!("方法调用超时: {} ({}ms)", method, timeout_ms), logs);
        }

        match outcome {
            Err(_) => call_err(format!("方法调用超时: {} ({}ms)", method, timeout_ms), logs),
            Ok(Err(e)) => call_err(format!("JS 线程错误: {}", e), logs),
            Ok(Ok(Err(e))) => call_err(format!("引擎调用失败: {}", e), logs),
            Ok(Ok(Ok(json))) => match serde_json::from_str::<serde_json::Value>(&json) {
                Ok(v) if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) => {
                    EngineCallResult {
                        ok: true,
                        error: None,
                        data: v.get("data").cloned(),
                        logs,
                        // 兜底通道：load settle 窗口外迟到的自报更新随本次调用送达
                        lx_update_alerts: self.drain_pending_lx_alerts(),
                    }
                }
                Ok(v) => {
                    let error = v
                        .get("error")
                        .and_then(|x| x.as_str())
                        .unwrap_or("方法调用失败")
                        .to_string();
                    call_err(error, logs)
                }
                Err(e) => call_err(format!("调用结果解析失败: {}", e), logs),
            },
        }
    }

    pub async fn unload(&self, plugin_id: &str) {
        self.destroy(plugin_id).await;
    }

    pub async fn unload_all(&self) {
        let instances: Vec<Arc<PluginInstance>> = self
            .instances
            .lock()
            .await
            .drain()
            .map(|(_, v)| v)
            .collect();
        for inst in instances {
            self.shutdown_instance(&inst).await;
        }
    }
}

fn extract_first_arg(args_json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(args_json) {
        Ok(serde_json::Value::Array(items)) => match items.into_iter().next() {
            Some(first) => first.to_string(),
            None => "null".to_string(),
        },
        _ => args_json.to_string(),
    }
}

// ==================== 全局引擎（移动端单例） ====================

use std::sync::OnceLock;

static ENGINE: OnceLock<PluginEngine> = OnceLock::new();

/// 获取全局插件引擎。首次调用时以 `data_dir` 初始化存储路径。
pub fn global_engine(data_dir: &str) -> &'static PluginEngine {
    ENGINE.get_or_init(|| {
        let store_path = std::path::Path::new(data_dir).join("plugin_host_store.json");
        PluginEngine::new(Some(store_path))
    })
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
