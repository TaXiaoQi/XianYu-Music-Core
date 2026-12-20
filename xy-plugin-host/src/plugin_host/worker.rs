use super::*;
use std::future::Future;
use std::sync::atomic::AtomicBool;

/// 每插件独占线程的原生栈大小（深递归 QuickJS 字节码 + 释放深度对象链）。
/// 线程栈按需提交物理页，64MB 是虚拟地址保留，不会常驻 RSS。
const PLUGIN_THREAD_STACK: usize = 64 * 1024 * 1024;

fn worker_thread_name(plugin_id: &str) -> String {
    let clean: String = plugin_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(20)
        .collect();
    if clean.is_empty() {
        "plugin".to_string()
    } else {
        format!("plugin-{clean}")
    }
}

/// 插件独占执行线程：每个插件实例拥有独立的 OS 线程（64MB 栈）+ 独立的
/// current_thread tokio runtime。插件的 QuickJS 运行时/上下文、加载、调用、
/// background drive() 与销毁释放都在该线程上执行，单插件死循环/深递归不会
/// 影响其他插件或宿主线程（per-thread interrupt handler 独立生效）。
pub(super) struct PluginWorker {
    handle: tokio::runtime::Handle,
    stop_tx: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    join: StdMutex<Option<std::thread::JoinHandle<()>>>,
    done_rx: StdMutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    thread_id: std::thread::ThreadId,
    stopped: AtomicBool,
}

impl PluginWorker {
    pub(super) fn spawn(plugin_id: &str) -> Result<Arc<Self>, HostError> {
        let (handle_tx, handle_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let join = std::thread::Builder::new()
            .name(worker_thread_name(plugin_id))
            .stack_size(PLUGIN_THREAD_STACK)
            .spawn(move || {
                // 退出守卫：仅在线程内完成 runtime/tasks/QuickJS 资源释放后才通知
                // 等待方（提前返回/构建失败/panic 展开时也会随局部变量析构通知）。
                let done_guard = done_tx;
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let info = (rt.handle().clone(), std::thread::current().id());
                if handle_tx.send(info).is_err() {
                    return;
                }
                // 常驻泵：驱动该插件自己的全部 JS / native 异步任务，直到收到停止信号
                rt.block_on(async move {
                    let _ = stop_rx.await;
                });
                // 显式在原线程上释放 runtime：取消并 drop 所有任务（含仍持有 ctx 的
                // 超时调用任务），确保 QuickJS 上下文/运行时最终在线程内释放。
                drop(rt);
                drop(done_guard);
            })
            .map_err(|e| HostError::new(format!("启动插件线程失败: {e}")))?;
        let (handle, thread_id) = handle_rx
            .recv()
            .map_err(|_| HostError::new("插件线程初始化失败"))?;
        Ok(Arc::new(Self {
            handle,
            stop_tx: StdMutex::new(Some(stop_tx)),
            join: StdMutex::new(Some(join)),
            done_rx: StdMutex::new(Some(done_rx)),
            thread_id,
            stopped: AtomicBool::new(false),
        }))
    }

    /// 把一段驱动 future 调度到该插件线程执行并等待结果。
    pub(super) async fn run<F, T>(&self, fut: F) -> Result<T, HostError>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        if self.stopped.load(Ordering::Acquire) {
            return Err(HostError::new("插件线程已停止"));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.handle.spawn(async move {
            let out = fut.await;
            let _ = tx.send(out);
        });
        rx.await.map_err(|_| HostError::new("插件 JS 任务已被丢弃"))
    }

    pub(super) fn spawn_detached<F>(&self, fut: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if !self.stopped.load(Ordering::Acquire) {
            self.handle.spawn(fut);
        }
    }

    fn is_current_thread(&self) -> bool {
        std::thread::current().id() == self.thread_id
    }

    /// 在一个 Custom Drop 中把对象送回插件线程释放（深堆释放避免打穿调用方栈）。
    pub(super) fn drop_on_worker_thread<T: Send + 'static>(&self, value: T) {
        if self.is_current_thread() || self.stopped.load(Ordering::Acquire) {
            drop(value);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.handle.spawn(async move {
            drop(value);
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }

    /// 通知该线程退出常驻泵（幂等，不等待退出）。
    fn signal_stop(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(tx) = self
            .stop_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = tx.send(());
        }
    }

    /// 停止该插件线程并在预算内等待其退出后 join；超时返回 false（线程脱离，
    /// 由 `Drop` 释放 join handle，不阻塞宿主）。返回 true 表示线程已完全回收。
    pub(super) async fn stop_and_join(&self, wait: Duration) -> bool {
        self.signal_stop();
        if self.is_current_thread() {
            return false;
        }
        let done = self
            .done_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(done) = done else {
            return false;
        };
        let exited = tokio::time::timeout(wait, async move {
            let _ = done.await;
        })
        .await
        .is_ok();
        if !exited {
            return false;
        }
        if let Some(join) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = join.join();
        }
        true
    }
}

impl Drop for PluginWorker {
    fn drop(&mut self) {
        // 兜底：实例未走正常 unload 路径时也通知线程退出；join handle 随结构体
        // 析构自动脱离，避免在 Drop 中无限阻塞宿主线程。
        self.signal_stop();
    }
}
