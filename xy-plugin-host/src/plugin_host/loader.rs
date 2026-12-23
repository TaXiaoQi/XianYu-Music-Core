use super::*;

impl PluginEngine {
    async fn create_runtime() -> Result<(AsyncRuntime, AsyncContext, Arc<AtomicI64>), HostError> {
        let runtime = AsyncRuntime::new().map_err(|e| e.to_string())?;
        runtime.set_memory_limit(MEMORY_LIMIT).await;
        runtime.set_max_stack_size(MAX_STACK_SIZE).await;
        let deadline = Arc::new(AtomicI64::new(0));
        let d = deadline.clone();
        runtime
            .set_interrupt_handler(Some(Box::new(move || {
                let until = d.load(Ordering::Relaxed);
                if until <= 0 {
                    return false;
                }
                now_ms() >= until
            })))
            .await;
        let ctx = AsyncContext::full(&runtime)
            .await
            .map_err(|e| e.to_string())?;
        Ok((runtime, ctx, deadline))
    }

    /// 环境初始化：原生桥 + shim + 依赖包 + __xyPostSetup
    async fn setup_context(
        http: &Arc<HttpBridge>,
        store: &Arc<PluginStore>,
        ctx: &AsyncContext,
        logs: &Arc<StdMutex<Vec<EngineLog>>>,
        current_call: &Arc<AtomicU64>,
        plugin_id: &str,
        pending_lx_alerts: &Arc<StdMutex<Vec<serde_json::Value>>>,
    ) -> Result<(), HostError> {
        ctx.async_with(async |ctx| {
            let http = http.clone();
            let store = store.clone();
            let inner: rquickjs::Result<()> = (|| {
                register_bridges(
                    &ctx,
                    &http,
                    &store,
                    logs,
                    current_call,
                    plugin_id,
                    pending_lx_alerts,
                )?;
                ctx.eval::<(), _>(HOST_SHIM_JS)?;
                ctx.eval::<(), _>(PACKAGES_BUNDLE_JS)?;
                let globals = ctx.globals();
                let post: Function = globals.get("__xyPostSetup")?;
                post.call::<_, ()>(())
            })();
            inner.map_err(|e| HostError::from(engine_error_message(&ctx, &e)))
        })
        .await
        .map_err(|e| HostError::from(e.to_string()))
        .and_then(|r| r)
    }

    pub async fn load_musicfree(
        &self,
        plugin_id: &str,
        script: &str,
        user_vars_json: &str,
    ) -> EngineLoadResult {
        self.destroy(plugin_id).await;

        if script.trim().is_empty() {
            return load_err("插件内容为空".to_string());
        }

        // 每个插件独占 64MB 栈 OS 线程 + 独立 current_thread runtime：
        // 加载/初始化/后续调用/释放全部在该插件线程上执行，互不阻塞。
        let worker = match PluginWorker::spawn(plugin_id) {
            Ok(w) => w,
            Err(e) => return load_err(String::from(e)),
        };
        let prepared = worker
            .run(prepare_musicfree(
                self.http.clone(),
                self.store.clone(),
                self.pending_lx_alerts.clone(),
                plugin_id.to_string(),
                script.to_string(),
                user_vars_json.to_string(),
            ))
            .await;

        let prepared = match prepared {
            Ok(p) => p,
            Err(e) => {
                stop_worker(plugin_id, &worker).await;
                return load_err(String::from(e));
            }
        };

        let result = prepared.result;
        if result.ok {
            let live = prepared.live.expect("ok load carries live parts");
            let metadata = result.metadata.clone().unwrap_or(serde_json::Value::Null);
            let instance = Arc::new(PluginInstance {
                id: plugin_id.to_string(),
                kind: PluginKind::MusicFree,
                metadata: metadata.clone(),
                state: StdMutex::new(InstanceState {
                    live: Some(LiveRuntime {
                        runtime: live.runtime,
                        ctx: live.ctx,
                    }),
                    destroyed: false,
                }),
                worker,
                deadline_ms: live.deadline,
                call_seq: Arc::new(AtomicU64::new(0)),
                current_call: live.current_call,
                logs: live.logs,
                call_lock: AsyncMutex::new(()),
            });
            self.instances
                .lock()
                .await
                .insert(plugin_id.to_string(), instance);
        } else {
            stop_worker(plugin_id, &worker).await;
        }
        result
    }

    pub async fn load_lx(
        &self,
        plugin_id: &str,
        script: &str,
        script_info_json: &str,
    ) -> EngineLoadResult {
        self.destroy(plugin_id).await;

        if script.trim().is_empty() {
            return load_err("插件内容为空".to_string());
        }

        let worker = match PluginWorker::spawn(plugin_id) {
            Ok(w) => w,
            Err(e) => return load_err(String::from(e)),
        };
        let prepared = worker
            .run(prepare_lx(
                self.http.clone(),
                self.store.clone(),
                self.pending_lx_alerts.clone(),
                plugin_id.to_string(),
                script.to_string(),
                script_info_json.to_string(),
            ))
            .await;

        let prepared = match prepared {
            Ok(p) => p,
            Err(e) => {
                stop_worker(plugin_id, &worker).await;
                return load_err(String::from(e));
            }
        };

        let mut result = prepared.result;
        if result.ok {
            let live = prepared.live.expect("ok load carries live parts");
            let metadata = result.metadata.clone().unwrap_or(serde_json::Value::Null);
            // 常驻 drive 同样跑在该插件自己的线程/runtime 上：idle() 会在 executor
            // 首次 Empty 时提前返回，而 LX 脚本常在 init 后经 setTimeout/异步 HTTP
            // 自调 checkUpdate()/send(updateAlert)，drive() 持续驱动直到随实例销毁。
            let rt_handle = live.runtime.clone();
            let worker_for_drive = worker.clone();
            let instance = Arc::new(PluginInstance {
                id: plugin_id.to_string(),
                kind: PluginKind::Lx,
                metadata: metadata.clone(),
                state: StdMutex::new(InstanceState {
                    live: Some(LiveRuntime {
                        runtime: live.runtime,
                        ctx: live.ctx,
                    }),
                    destroyed: false,
                }),
                worker,
                deadline_ms: live.deadline,
                call_seq: Arc::new(AtomicU64::new(0)),
                current_call: live.current_call,
                logs: live.logs,
                call_lock: AsyncMutex::new(()),
            });
            self.instances
                .lock()
                .await
                .insert(plugin_id.to_string(), instance);
            worker_for_drive.spawn_detached(async move {
                let _ = rt_handle.drive().await;
            });
            result.lx_update_alerts = self.drain_pending_lx_alerts();
        } else {
            stop_worker(plugin_id, &worker).await;
        }
        result
    }
}

/// 池内加载产出：结果 + 成功时携带待登记的活实例部件。
struct PreparedLoad {
    result: EngineLoadResult,
    live: Option<PreparedLive>,
}

struct PreparedLive {
    runtime: AsyncRuntime,
    ctx: AsyncContext,
    deadline: Arc<AtomicI64>,
    logs: Arc<StdMutex<Vec<EngineLog>>>,
    current_call: Arc<AtomicU64>,
}

fn failed(result: EngineLoadResult) -> PreparedLoad {
    PreparedLoad { result, live: None }
}

async fn prepare_musicfree(
    http: Arc<HttpBridge>,
    store: Arc<PluginStore>,
    pending_lx_alerts: Arc<StdMutex<Vec<serde_json::Value>>>,
    plugin_id: String,
    script: String,
    user_vars_json: String,
) -> PreparedLoad {
    let (runtime, ctx, deadline) = match PluginEngine::create_runtime().await {
        Ok(x) => x,
        Err(e) => return failed(load_err(String::from(e))),
    };

    let logs = Arc::new(StdMutex::new(Vec::new()));
    let current_call = Arc::new(AtomicU64::new(0));

    deadline.store(now_ms() + LOAD_TIMEOUT_MS as i64, Ordering::Relaxed);

    let setup_result = PluginEngine::setup_context(
        &http,
        &store,
        &ctx,
        &logs,
        &current_call,
        &plugin_id,
        &pending_lx_alerts,
    )
    .await;
    let load_json: Result<String, HostError> = match setup_result {
        Err(e) => Err(e),
        Ok(()) => {
            let outcome =
                tokio::time::timeout(Duration::from_millis(LOAD_TIMEOUT_MS + 2000), async {
                    ctx.async_with(async |ctx| -> Result<String, HostError> {
                        let globals = ctx.globals();
                        let inner: rquickjs::Result<String> = (|| {
                            let load: Function = globals.get("__xyLoadMusicFree")?;
                            load.call((script.as_str(), user_vars_json.as_str()))
                        })();
                        inner.map_err(|e| HostError::from(engine_error_message(&ctx, &e)))
                    })
                    .await
                    .map_err(|e| HostError::from(e.to_string()))
                    .and_then(|r| r)
                })
                .await;
            match outcome {
                Err(_) => Err(HostError::from("插件加载超时(30s)".to_string())),
                Ok(Err(e)) => Err(e),
                Ok(Ok(json)) => Ok(json),
            }
        }
    };
    // 失败（尤其外层超时）时池内任务可能仍持有 ctx 在跑 JS：置过期 deadline
    // 让中断处理器尽快掐断；成功路径转入空闲中断窗口（防后台失控循环）。
    deadline.store(
        if load_json.is_err() {
            1
        } else {
            now_ms() + IDLE_DEADLINE_MS
        },
        Ordering::Relaxed,
    );

    let json = match load_json {
        Ok(json) => json,
        Err(e) => return failed(load_err(String::from(e))),
    };

    let parsed = match serde_json::from_str::<serde_json::Value>(&json) {
        Ok(v) => v,
        Err(e) => {
            return failed(EngineLoadResult {
                ok: false,
                error: Some(format!("插件加载结果解析失败: {}", e)),
                metadata: None,
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            })
        }
    };

    if parsed.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        let metadata = parsed
            .get("metadata")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        PreparedLoad {
            result: EngineLoadResult {
                ok: true,
                error: None,
                metadata: Some(metadata),
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            },
            live: Some(PreparedLive {
                runtime,
                ctx,
                deadline,
                logs,
                current_call,
            }),
        }
    } else {
        let error = parsed
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("插件加载失败")
            .to_string();
        PreparedLoad {
            result: EngineLoadResult {
                ok: false,
                error: Some(error),
                metadata: None,
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            },
            live: None,
        }
    }
}

async fn prepare_lx(
    http: Arc<HttpBridge>,
    store: Arc<PluginStore>,
    pending_lx_alerts: Arc<StdMutex<Vec<serde_json::Value>>>,
    plugin_id: String,
    script: String,
    script_info_json: String,
) -> PreparedLoad {
    let (runtime, ctx, deadline) = match PluginEngine::create_runtime().await {
        Ok(x) => x,
        Err(e) => return failed(load_err(String::from(e))),
    };

    let logs = Arc::new(StdMutex::new(Vec::new()));
    let current_call = Arc::new(AtomicU64::new(0));

    deadline.store(now_ms() + LOAD_TIMEOUT_MS as i64, Ordering::Relaxed);

    let setup_result = PluginEngine::setup_context(
        &http,
        &store,
        &ctx,
        &logs,
        &current_call,
        &plugin_id,
        &pending_lx_alerts,
    )
    .await;
    let load_json: Result<String, HostError> = match setup_result {
        Err(e) => Err(e),
        Ok(()) => {
            let outcome =
                tokio::time::timeout(Duration::from_millis(LOAD_TIMEOUT_MS + 2000), async {
                    ctx.async_with(async |ctx| -> Result<String, HostError> {
                        let globals = ctx.globals();
                        let inner: rquickjs::Result<Option<String>> = (|| {
                            let setup: Function = globals.get("__xySetupLx")?;
                            let setup_result: Value =
                                setup.call((script_info_json.as_str(), script.as_str()))?;
                            if !setup_result.is_null() && !setup_result.is_undefined() {
                                // 同步加载失败，返回错误 JSON
                                let s = rquickjs::String::from_js(&ctx, setup_result)?;
                                return Ok(Some(s.to_string()?));
                            }
                            Ok(None)
                        })();
                        match inner {
                            Err(e) => return Err(HostError::from(engine_error_message(&ctx, &e))),
                            Ok(Some(json)) => return Ok(json),
                            Ok(None) => {}
                        }
                        // 等待 inited 事件（驱动 job 队列直到 resolve/reject）
                        let init_promise: Promise = match globals.get("__xyLxInitPromise") {
                            Ok(p) => p,
                            Err(e) => return Err(HostError::from(engine_error_message(&ctx, &e))),
                        };
                        promise_to_json(&ctx, init_promise)
                            .await
                            .map_err(|e| HostError::from(engine_error_message(&ctx, &e)))
                    })
                    .await
                    .map_err(|e| HostError::from(e.to_string()))
                    .and_then(|r| r)
                })
                .await;
            match outcome {
                Err(_) => Err(HostError::from("LX 插件初始化超时(30s)".to_string())),
                Ok(Err(e)) => Err(e),
                Ok(Ok(json)) => Ok(json),
            }
        }
    };
    // 同 prepare_musicfree：失败时掐断仍在跑的 JS；成功转入空闲中断窗口
    deadline.store(
        if load_json.is_err() {
            1
        } else {
            now_ms() + IDLE_DEADLINE_MS
        },
        Ordering::Relaxed,
    );

    let json = match load_json {
        Ok(json) => json,
        Err(e) => return failed(load_err(String::from(e))),
    };

    let parsed = match serde_json::from_str::<serde_json::Value>(&json) {
        Ok(v) => v,
        Err(e) => {
            return failed(EngineLoadResult {
                ok: false,
                error: Some(format!("LX 插件初始化结果解析失败: {}", e)),
                metadata: None,
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            })
        }
    };

    if parsed.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        let metadata = parsed
            .get("initInfo")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        // runtime 即将 move 进实例，先克隆句柄用于 settle 驱动。
        // LX 脚本常在 init 中自调 checkUpdate()，其 HTTP 响应往往在
        // send(inited) 之后才到达；此处仍在 JS 线程上给一个短落地窗口，
        // 让自报更新进入 pending 队列随加载结果送达（上限 1500ms）。
        let rt_handle = runtime.clone();
        let _ = tokio::time::timeout(Duration::from_millis(1500), rt_handle.idle()).await;
        PreparedLoad {
            result: EngineLoadResult {
                ok: true,
                error: None,
                metadata: Some(metadata),
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            },
            live: Some(PreparedLive {
                runtime,
                ctx,
                deadline,
                logs,
                current_call,
            }),
        }
    } else {
        let error = parsed
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("LX 插件初始化失败")
            .to_string();
        PreparedLoad {
            result: EngineLoadResult {
                ok: false,
                error: Some(error),
                metadata: None,
                logs: take_logs(&logs, 0),
                lx_update_alerts: None,
            },
            live: None,
        }
    }
}
