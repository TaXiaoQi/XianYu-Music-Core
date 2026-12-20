use super::*;

const TEST_SCRIPT: &str = r#"
module.exports = {
  platform: 'test',
  version: '1.0.0',
  async spin(ms) {
    const end = Date.now() + ms;
    while (Date.now() < end) {}
    return 'spun';
  },
  async ping(v) { return v; }
};
"#;

const HANG_SCRIPT: &str = r#"
module.exports = {
  platform: 'test',
  version: '1.0.0',
  async never() { return new Promise(() => {}); },
  async ping(v) { return v; }
};
"#;

#[tokio::test]
async fn plugins_run_on_independent_threads() {
    let engine = Arc::new(PluginEngine::new(None));
    assert!(engine.load_musicfree("a", TEST_SCRIPT, "{}").await.ok);
    assert!(engine.load_musicfree("b", TEST_SCRIPT, "{}").await.ok);

    let ping = engine.call("b", "ping", r#"["pong"]"#, None, 1000).await;
    assert!(ping.ok, "{:?}", ping.error);
    assert_eq!(ping.data, Some(serde_json::json!("pong")));

    // A 在自己的线程里同步忙等 ~700ms；B 的调用不应被阻塞
    let engine_a = engine.clone();
    let spin_task =
        tokio::spawn(async move { engine_a.call("a", "spin", "[700]", None, 5000).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    let ping_b = engine.call("b", "ping", r#"["ok"]"#, None, 1000).await;
    let elapsed = started.elapsed();
    assert!(ping_b.ok, "{:?}", ping_b.error);
    assert!(
        elapsed < Duration::from_millis(500),
        "B 被 A 阻塞了 {}ms",
        elapsed.as_millis()
    );
    let spin = spin_task.await.unwrap();
    assert!(spin.ok, "{:?}", spin.error);
    assert_eq!(spin.data, Some(serde_json::json!("spun")));

    // A 触发超时/中断只销毁 A，B 仍正常
    let hang = engine.call("a", "spin", "[60000]", None, 150).await;
    assert!(!hang.ok);
    let ping2 = engine.call("b", "ping", r#"["alive"]"#, None, 1000).await;
    assert!(ping2.ok, "{:?}", ping2.error);
    assert_eq!(ping2.data, Some(serde_json::json!("alive")));

    engine.unload_all().await;
}

#[tokio::test]
async fn unloading_hanging_plugin_is_prompt_and_isolated() {
    let engine = Arc::new(PluginEngine::new(None));
    assert!(engine.load_musicfree("hang", HANG_SCRIPT, "{}").await.ok);
    assert!(engine.load_musicfree("ok", TEST_SCRIPT, "{}").await.ok);

    let engine_call = engine.clone();
    let call_task =
        tokio::spawn(async move { engine_call.call("hang", "never", "[]", None, 60_000).await });
    tokio::time::sleep(Duration::from_millis(100)).await;

    // 挂起在永不 resolve 的 Promise 上时，卸载不能等满调用超时，且必须回收线程
    let unloaded = tokio::time::timeout(Duration::from_secs(3), engine.unload("hang")).await;
    assert!(unloaded.is_ok(), "unload 被挂起调用阻塞");

    let call_result = tokio::time::timeout(Duration::from_secs(3), call_task)
        .await
        .expect("挂起调用应随卸载结束")
        .expect("call task join");
    assert!(!call_result.ok, "卸载后在途调用应失败");

    let ping = engine.call("ok", "ping", r#"["still"]"#, None, 1000).await;
    assert!(ping.ok, "{:?}", ping.error);
    assert_eq!(ping.data, Some(serde_json::json!("still")));

    engine.unload_all().await;
}

#[tokio::test]
async fn reloading_plugin_cancels_inflight_call() {
    let engine = Arc::new(PluginEngine::new(None));
    assert!(engine.load_musicfree("p", HANG_SCRIPT, "{}").await.ok);

    let engine_call = engine.clone();
    let call_task =
        tokio::spawn(async move { engine_call.call("p", "never", "[]", None, 60_000).await });
    tokio::time::sleep(Duration::from_millis(100)).await;

    // 同 id 重载先销毁旧实例：旧线程上的挂起调用必须被取消，不能拖住加载
    let reloaded = tokio::time::timeout(
        Duration::from_secs(3),
        engine.load_musicfree("p", TEST_SCRIPT, "{}"),
    )
    .await
    .expect("重载被旧实例的挂起调用阻塞");
    assert!(reloaded.ok, "{:?}", reloaded.error);

    let old_result = tokio::time::timeout(Duration::from_secs(3), call_task)
        .await
        .expect("旧调用应随旧实例销毁结束")
        .expect("old call task join");
    assert!(!old_result.ok, "旧实例的在途调用应失败");

    let ping = engine.call("p", "ping", r#"["new"]"#, None, 1000).await;
    assert!(ping.ok, "{:?}", ping.error);
    assert_eq!(ping.data, Some(serde_json::json!("new")));

    engine.unload_all().await;
}

#[tokio::test]
async fn failed_load_cleans_up_and_can_reload() {
    let engine = PluginEngine::new(None);
    let bad = engine.load_musicfree("x", "function (", "{}").await;
    assert!(!bad.ok);

    let ok = engine.load_musicfree("x", TEST_SCRIPT, "{}").await;
    assert!(ok.ok, "{:?}", ok.error);
    let ping = engine.call("x", "ping", r#"["ok"]"#, None, 1000).await;
    assert!(ping.ok, "{:?}", ping.error);
    assert_eq!(ping.data, Some(serde_json::json!("ok")));

    engine.unload_all().await;
}
