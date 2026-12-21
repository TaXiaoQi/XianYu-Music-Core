use super::*;

// ==================== zlib 桥实现 ====================

/// zlib 解压输出上限：防止插件传压缩炸弹把 native 侧内存打爆
/// （QuickJS 的 MEMORY_LIMIT 管不到 Rust 侧分配）。
const MAX_INFLATE_BYTES: usize = 32 * 1024 * 1024;

fn inflate_bytes(method: &str, data: &[u8]) -> Result<Vec<u8>, HostError> {
    use std::io::Read;
    let mut out = Vec::new();
    let effective = match method {
        "gzip" | "zlib" | "raw" => method,
        _ => {
            if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
                "gzip"
            } else if !data.is_empty() && data[0] == 0x78 {
                "zlib"
            } else {
                "raw"
            }
        }
    };
    let mut read_capped = |reader: &mut dyn Read| -> Result<(), HostError> {
        let mut limited = reader.take((MAX_INFLATE_BYTES + 1) as u64);
        limited.read_to_end(&mut out).map_err(|e| e.to_string())?;
        if out.len() > MAX_INFLATE_BYTES {
            return Err(HostError::from(format!(
                "解压输出超过上限（{} 字节）",
                MAX_INFLATE_BYTES
            )));
        }
        Ok(())
    };
    match effective {
        "gzip" => {
            let mut d = flate2::read::GzDecoder::new(data);
            read_capped(&mut d)?;
        }
        "zlib" => {
            let mut d = flate2::read::ZlibDecoder::new(data);
            read_capped(&mut d)?;
        }
        _ => {
            let mut d = flate2::read::DeflateDecoder::new(data);
            read_capped(&mut d)?;
        }
    }
    Ok(out)
}

fn deflate_bytes(method: &str, data: &[u8]) -> Result<Vec<u8>, HostError> {
    use std::io::Write;
    match method {
        "gzip" => {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).map_err(|e| e.to_string())?;
            e.finish()
                .map_err(|e| e.to_string())
                .map_err(HostError::from)
        }
        "zlib" => {
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).map_err(|e| e.to_string())?;
            e.finish()
                .map_err(|e| e.to_string())
                .map_err(HostError::from)
        }
        _ => {
            let mut e =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).map_err(|e| e.to_string())?;
            e.finish()
                .map_err(|e| e.to_string())
                .map_err(HostError::from)
        }
    }
}

// ==================== 原生桥注册 ====================

pub(super) fn register_bridges<'js>(
    ctx: &Ctx<'js>,
    http: &Arc<HttpBridge>,
    store: &Arc<PluginStore>,
    logs: &Arc<StdMutex<Vec<EngineLog>>>,
    current_call: &Arc<AtomicU64>,
    plugin_id: &str,
    pending_lx_alerts: &Arc<StdMutex<Vec<serde_json::Value>>>,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();

    // ---- __xyNativeUpdateAlert(json) 同步（LX 插件自报更新，入待处理队列）----
    {
        let plugin_id = plugin_id.to_string();
        let pending = pending_lx_alerts.clone();
        let f = Function::new(ctx.clone(), move |json: String| {
            if let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&json) {
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert(
                        "pluginId".to_string(),
                        serde_json::Value::String(plugin_id.clone()),
                    );
                    let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.len() < 16 {
                        guard.push(payload);
                    }
                }
            }
        })?;
        globals.set("__xyNativeUpdateAlert", f)?;
    }

    // ---- __xyNativeLog(level, message) 同步 ----
    {
        let logs = logs.clone();
        let current_call = current_call.clone();
        let f = Function::new(ctx.clone(), move |level: String, message: String| {
            let call_id = current_call.load(Ordering::Relaxed);
            let mut guard = logs.lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() < MAX_LOG_ENTRIES {
                guard.push(EngineLog {
                    level,
                    message,
                    call_id,
                });
            }
        })?;
        globals.set("__xyNativeLog", f)?;
    }

    // ---- __xyNativeDelay(ms) 异步 ----
    {
        let f = Function::new(
            ctx.clone(),
            Async(|ms: f64| async move {
                let ms = if ms.is_finite() && ms > 0.0 {
                    ms.min(120_000.0)
                } else {
                    0.0
                };
                if ms >= 1.0 {
                    tokio::time::sleep(Duration::from_millis(ms as u64)).await;
                }
                Ok::<(), rquickjs::Error>(())
            }),
        )?;
        globals.set("__xyNativeDelay", f)?;
    }

    // ---- __xyNativeRandomBytes(n) -> base64 同步 ----
    {
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx, n: f64| -> rquickjs::Result<String> {
                let n = if n.is_finite() && n > 0.0 {
                    n.min(65_536.0) as usize
                } else {
                    0
                };
                let mut buf = vec![0u8; n];
                getrandom::fill(&mut buf)
                    .map_err(|e| Exception::throw_message(&ctx, &format!("random: {}", e)))?;
                Ok(general_purpose::STANDARD.encode(&buf))
            },
        )?;
        globals.set("__xyNativeRandomBytes", f)?;
    }

    // ---- __xyNativeInflate / __xyNativeDeflate(method, base64) -> base64 同步 ----
    {
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx, method: String, data_b64: String| -> rquickjs::Result<String> {
                let data = general_purpose::STANDARD
                    .decode(data_b64.as_bytes())
                    .map_err(|e| Exception::throw_message(&ctx, &format!("inflate: {}", e)))?;
                inflate_bytes(&method, &data)
                    .map_err(|e| Exception::throw_message(&ctx, &e))
                    .map(|out| general_purpose::STANDARD.encode(out))
            },
        )?;
        globals.set("__xyNativeInflate", f)?;
    }
    {
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx, method: String, data_b64: String| -> rquickjs::Result<String> {
                let data = general_purpose::STANDARD
                    .decode(data_b64.as_bytes())
                    .map_err(|e| Exception::throw_message(&ctx, &format!("deflate: {}", e)))?;
                deflate_bytes(&method, &data)
                    .map_err(|e| Exception::throw_message(&ctx, &e))
                    .map(|out| general_purpose::STANDARD.encode(out))
            },
        )?;
        globals.set("__xyNativeDeflate", f)?;
    }

    // ---- __xyNativeDecodeText(base64, label) -> string 同步（浏览器 TextDecoder 语义）----
    // 插件（如 Baka 酷我）用 new TextDecoder("gb18030") 解码歌词，shim 无法用
    // 纯 JS 覆盖全部 WHATWG 编码标签，统一桥到 encoding_rs 解码
    {
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx, data_b64: String, label: String| -> rquickjs::Result<String> {
                let data = general_purpose::STANDARD
                    .decode(data_b64.as_bytes())
                    .map_err(|e| Exception::throw_message(&ctx, &format!("decodeText: {}", e)))?;
                let encoding =
                    encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| {
                        Exception::throw_message(
                            &ctx,
                            &format!("The encoding label provided ('{label}') is invalid."),
                        )
                    })?;
                let (text, _, _) = encoding.decode(&data);
                Ok(text.into_owned())
            },
        )?;
        globals.set("__xyNativeDecodeText", f)?;
    }

    // ---- __xyNativeHttpRequest 异步 ----
    {
        let http = http.clone();
        let f = Function::new(
            ctx.clone(),
            Async(
                move |method: String,
                      url: String,
                      headers_json: String,
                      body: String,
                      timeout_ms: f64,
                      follow: f64,
                      want_binary: bool| {
                    let http = http.clone();
                    async move {
                        let headers: HashMap<String, String> =
                            serde_json::from_str(&headers_json).unwrap_or_default();
                        let timeout_ms = if timeout_ms.is_finite() && timeout_ms > 0.0 {
                            timeout_ms as u64
                        } else {
                            0
                        };
                        let follow = if follow.is_finite() {
                            follow as i64
                        } else {
                            -1
                        };
                        let body = if body.is_empty() { None } else { Some(body) };
                        let resp = http
                            .request(
                                &method,
                                &url,
                                headers,
                                body,
                                timeout_ms,
                                follow,
                                want_binary,
                            )
                            .await;
                        let json = serde_json::to_string(&resp)
                            .unwrap_or_else(|_| "{\"error\":\"响应序列化失败\"}".to_string());
                        Ok::<String, rquickjs::Error>(json)
                    }
                },
            ),
        )?;
        globals.set("__xyNativeHttpRequest", f)?;
    }

    // ---- Cookie 桥（异步，返回 {ok,data/error} JSON）----
    {
        let store = store.clone();
        let f = Function::new(
            ctx.clone(),
            Async(move |url: String, cookie_json: String| {
                let store = store.clone();
                async move {
                    let payload = match serde_json::from_str::<serde_json::Value>(&cookie_json) {
                        Ok(v) => v,
                        Err(e) => {
                            return Ok::<String, rquickjs::Error>(json_error(&e.to_string()));
                        }
                    };
                    let name = payload.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    let value = payload.get("value").and_then(|x| x.as_str()).unwrap_or("");
                    let domain = payload.get("domain").and_then(|x| x.as_str());
                    let ok = store.set_cookie(&url, name, value, domain);
                    Ok::<String, rquickjs::Error>(json_ok_bool(ok))
                }
            }),
        )?;
        globals.set("__xyNativeCookieSet", f)?;
    }
    {
        let store = store.clone();
        let f = Function::new(
            ctx.clone(),
            Async(move |url: String| {
                let store = store.clone();
                async move {
                    let cookies = store.get_cookies_for_url(&url);
                    let json = serde_json::to_string(&cookies).unwrap_or_else(|_| "{}".to_string());
                    Ok::<String, rquickjs::Error>(format!("{{\"ok\":true,\"data\":{}}}", json))
                }
            }),
        )?;
        globals.set("__xyNativeCookieGet", f)?;
    }
    {
        let f = Function::new(
            ctx.clone(),
            Async(|| async move { Ok::<String, rquickjs::Error>("{\"ok\":true}".to_string()) }),
        )?;
        globals.set("__xyNativeCookieFlush", f)?;
    }

    // ---- Storage 桥 ----
    {
        let store = store.clone();
        let f = Function::new(
            ctx.clone(),
            Async(move |key: String, raw: String| {
                let store = store.clone();
                async move {
                    store.storage_set(&key, &raw);
                    Ok::<String, rquickjs::Error>("{\"ok\":true}".to_string())
                }
            }),
        )?;
        globals.set("__xyNativeStorageSet", f)?;
    }
    {
        let store = store.clone();
        let f = Function::new(
            ctx.clone(),
            Async(move |key: String| {
                let store = store.clone();
                async move {
                    let value = store.storage_get(&key);
                    let json = serde_json::to_string(&value).unwrap_or_else(|_| "null".to_string());
                    Ok::<String, rquickjs::Error>(format!("{{\"ok\":true,\"data\":{}}}", json))
                }
            }),
        )?;
        globals.set("__xyNativeStorageGet", f)?;
    }
    {
        let store = store.clone();
        let f = Function::new(
            ctx.clone(),
            Async(move |key: String| {
                let store = store.clone();
                async move {
                    store.storage_remove(&key);
                    Ok::<String, rquickjs::Error>("{\"ok\":true}".to_string())
                }
            }),
        )?;
        globals.set("__xyNativeStorageRemove", f)?;
    }

    Ok(())
}

fn json_error(message: &str) -> String {
    format!("{{\"ok\":false,\"error\":{}}}", json_quote(message))
}

/// 把 rquickjs 错误转成可读消息：JS 异常时提取异常消息与堆栈
pub(super) fn engine_error_message<'js>(ctx: &Ctx<'js>, e: &rquickjs::Error) -> String {
    if matches!(e, rquickjs::Error::Exception) {
        let v = ctx.catch();
        if v.is_null() || v.is_undefined() {
            return "QuickJS 异常（无详情）".to_string();
        }
        let msg = v
            .clone()
            .into_exception()
            .and_then(|exc| exc.message())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "QuickJS 异常（无消息）".to_string());
        let stack = v
            .as_object()
            .and_then(|obj| obj.get::<_, String>("stack").ok())
            .unwrap_or_default();
        if stack.is_empty() {
            msg
        } else {
            format!("{}\n{}", msg, stack)
        }
    } else {
        e.to_string()
    }
}

fn json_ok_bool(data: bool) -> String {
    format!("{{\"ok\":true,\"data\":{}}}", data)
}

/// promise 结果统一转 JSON 协议字符串（拒绝时提取异常消息）
pub(super) async fn promise_to_json<'js>(
    ctx: &Ctx<'js>,
    promise: Promise<'js>,
) -> rquickjs::Result<String> {
    match promise.into_future::<String>().await.catch(ctx) {
        Ok(s) => Ok(s),
        Err(CaughtError::Exception(exc)) => {
            let msg = exc.message().unwrap_or_else(|| "未知异常".to_string());
            Ok(json_error(&msg))
        }
        Err(CaughtError::Value(v)) => {
            if let Ok(s) = rquickjs::String::from_js(ctx, v) {
                if let Ok(text) = s.to_string() {
                    return Ok(json_error(&text));
                }
            }
            Ok(json_error("未知异常"))
        }
        Err(CaughtError::Error(e)) => Ok(json_error(&e.to_string())),
    }
}

/// 将调用 promise 链接到 __xyOk/__xyErr 序列化
pub(super) fn chain_result_serialization<'js>(
    globals: &rquickjs::Object<'js>,
    promise: Promise<'js>,
) -> rquickjs::Result<Promise<'js>> {
    let ok_fn: Function = globals.get("__xyOk")?;
    let err_fn: Function = globals.get("__xyErr")?;
    let then: Function = promise.then()?;
    then.call((This(promise), ok_fn, err_fn))
}
