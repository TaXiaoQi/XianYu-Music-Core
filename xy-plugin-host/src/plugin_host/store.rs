//! 插件 Cookie / Storage 持久化存储
//!
//! 原实现在前端 localStorage（pluginCookieStore.ts），插件引擎迁至 Rust 后
//! 由本模块接管：Cookie 存储为扁平 name -> {value, domain} 映射，
//! Storage 为 key -> string 映射，整体持久化到 app_data_dir/plugin_host_store.json。
//! 域名匹配为标准边界语义（host 等于 cookie 域或是其子域），杜绝双向子串
//! 匹配造成的 Cookie 外泄（`evil-qq.com` 不能拿到 `qq.com` 的 Cookie）。
//!
//! 持久化采用后台防抖写线程：突变方法只置 dirty 标记，由专用线程合并落盘，
//! 避免每次写入都在全局锁内做整库序列化 + rename 的磁盘 IO。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct CookieEntry {
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub domain: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PluginStoreData {
    #[serde(default)]
    pub cookies: HashMap<String, CookieEntry>,
    #[serde(default)]
    pub storage: HashMap<String, String>,
}

/// 落盘防抖间隔：短窗口内的多次突变合并为一次磁盘写。
const PERSIST_DEBOUNCE: Duration = Duration::from_millis(200);

/// 提取并校验 Cookie domain：domain 必须与请求 host 相同或是其父域（去掉前导点），
/// 防止插件借 `setCookie` 把任意域的 Cookie 注入到其他站点请求中。
fn normalize_cookie_domain(host: &str, domain: Option<&str>) -> Option<String> {
    let raw = domain.map(str::trim).filter(|d| !d.is_empty());
    match raw {
        None => {
            if host.is_empty() {
                None
            } else {
                Some(host.to_string())
            }
        }
        Some(d) => {
            let d = d.trim_start_matches('.').to_ascii_lowercase();
            if d.is_empty() || host.is_empty() {
                return None;
            }
            if host == d || host.ends_with(&format!(".{d}")) {
                Some(d)
            } else {
                None
            }
        }
    }
}

/// 域名边界匹配：host 等于 domain 或是其子域（`evil-qq.com` 不匹配 `qq.com`）。
fn host_matches_cookie_domain(host: &str, domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if d.is_empty() || host.is_empty() {
        return false;
    }
    host == d || host.ends_with(&format!(".{d}"))
}

fn url_hostname(url: &str) -> String {
    url::Url::parse(url)
        .map(|u| u.host_str().unwrap_or_default().to_lowercase())
        .unwrap_or_default()
}

fn write_snapshot(path: &std::path::Path, data: &PluginStoreData) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp = path.with_extension("json.tmp");
    let serialized = serde_json::to_string(data);
    match serialized {
        Ok(json) => {
            if let Err(e) = std::fs::write(&tmp, json) {
                log::warn!("plugin-store: 写入临时文件失败: {e}");
                return;
            }
            if let Err(e) = std::fs::rename(&tmp, path) {
                log::warn!("plugin-store: 落盘重命名失败: {e}");
                let _ = std::fs::remove_file(&tmp);
            }
        }
        Err(e) => log::warn!("plugin-store: 序列化失败: {e}"),
    }
}

/// 落盘状态机：
/// - `dirty`：存在尚未被快照覆盖的突变；
/// - `generation`：每次突变递增；`persisted`：最近一次成功写盘覆盖到的 generation；
/// - `stop`：宿主 Drop 时置位，persister 写完最后一轮后退出。
/// 先清 `dirty` 并锁定 generation 再取快照，避免「快照后清 dirty」丢突变；
/// 写盘完成后更新 `persisted` 并 `notify_all`，`flush()` 精确等待到自己的 generation。
#[derive(Default)]
struct PersistState {
    dirty: bool,
    generation: u64,
    persisted: u64,
    stop: bool,
}

pub struct PluginStore {
    data: Arc<Mutex<PluginStoreData>>,
    path: Option<std::path::PathBuf>,
    state: Arc<(Mutex<PersistState>, Condvar)>,
    persister: Option<std::thread::JoinHandle<()>>,
}

impl PluginStore {
    pub fn load(path: Option<std::path::PathBuf>) -> Self {
        let data = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<PluginStoreData>(&raw).ok())
            .unwrap_or_default();
        let data = Arc::new(Mutex::new(data));
        let state: Arc<(Mutex<PersistState>, Condvar)> =
            Arc::new((Mutex::new(PersistState::default()), Condvar::new()));
        let persister = path.as_ref().and_then(|p| {
            match spawn_persister(p.clone(), data.clone(), state.clone()) {
                Ok(handle) => Some(handle),
                Err(e) => {
                    log::warn!("plugin-store: 启动落盘线程失败，持久化已禁用: {e}");
                    None
                }
            }
        });
        Self {
            data,
            path,
            state,
            persister,
        }
    }

    /// 突变后置 dirty 标记并推进 generation，由后台线程防抖落盘。
    fn mark_dirty(&self) {
        let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
        st.dirty = true;
        st.generation = st.generation.wrapping_add(1);
        self.state.1.notify_all();
    }

    /// 同步落盘（宿主退出前调用；Drop 也会自动 flush）。
    /// 等待「本次调用之前的所有突变」被写入磁盘（带 5s 上限，避免磁盘故障挂死宿主）。
    pub fn flush(&self) {
        if self.path.is_none() {
            return;
        }
        self.mark_dirty();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
        let target = st.generation;
        while st.persisted < target {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, timeout) = self
                .state
                .1
                .wait_timeout(st, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            if timeout.timed_out() {
                break;
            }
        }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, PluginStoreData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 对应 setCookie(url, {name, value, domain?})
    pub fn set_cookie(&self, url: &str, name: &str, value: &str, domain: Option<&str>) -> bool {
        let host = url_hostname(url);
        if name.is_empty() {
            return false;
        }
        let Some(domain) = normalize_cookie_domain(&host, domain) else {
            return false;
        };
        {
            let mut data = self.data();
            data.cookies.insert(
                name.to_string(),
                CookieEntry {
                    value: value.to_string(),
                    domain,
                },
            );
        }
        self.mark_dirty();
        true
    }

    /// 对应 getCookies(url)：域名边界匹配（host 等于 cookie 域或是其子域）。
    pub fn get_cookies_for_url(&self, url: &str) -> HashMap<String, CookieEntry> {
        let host = url_hostname(url);
        if host.is_empty() {
            return HashMap::new();
        }
        let data = self.data();
        data.cookies
            .iter()
            .filter(|(_, c)| host_matches_cookie_domain(&host, &c.domain))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// 拼接 "name=value; ..." Cookie 请求头（对应 getCookiesForUrl）
    pub fn cookie_header_for_url(&self, url: &str) -> String {
        self.get_cookies_for_url(url)
            .iter()
            .map(|(name, c)| format!("{}={}", name, c.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// 域名包含指定关键字的 Cookie 头（对应 getPluginBilibiliCookies）
    pub fn cookie_header_for_domain(&self, domain_filter: &str) -> String {
        let filter = domain_filter.to_lowercase();
        let data = self.data();
        data.cookies
            .iter()
            .filter(|(_, c)| c.domain.to_lowercase().contains(&filter) && !c.value.is_empty())
            .map(|(name, c)| format!("{}={}", name, c.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// 对应 captureCookiesFromResponse：解析 Set-Cookie 行并存储
    pub fn capture_set_cookies(&self, url: &str, set_cookie_values: &[String]) {
        if set_cookie_values.is_empty() {
            return;
        }
        let host = url_hostname(url);
        if host.is_empty() {
            return;
        }
        let mut changed = false;
        {
            let mut data = self.data();
            for raw in set_cookie_values {
                let first = raw.split(';').next().unwrap_or("");
                let mut parts = first.splitn(2, '=');
                let name = parts.next().unwrap_or("").trim();
                let value = parts.next().unwrap_or("").trim();
                if name.is_empty() || value.is_empty() {
                    continue;
                }
                data.cookies.insert(
                    name.to_string(),
                    CookieEntry {
                        value: value.to_string(),
                        domain: host.clone(),
                    },
                );
                changed = true;
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    pub fn storage_set(&self, key: &str, value: &str) {
        {
            let mut data = self.data();
            data.storage.insert(key.to_string(), value.to_string());
        }
        self.mark_dirty();
    }

    pub fn storage_get(&self, key: &str) -> Option<String> {
        self.data().storage.get(key).cloned()
    }

    pub fn storage_remove(&self, key: &str) {
        let removed = {
            let mut data = self.data();
            data.storage.remove(key).is_some()
        };
        if removed {
            self.mark_dirty();
        }
    }

    /// 一次性迁移 localStorage 旧数据：Rust 侧已有的条目优先（更新），仅补缺
    pub fn import_local(
        &self,
        cookies: HashMap<String, CookieEntry>,
        storage: HashMap<String, String>,
    ) {
        let mut changed = false;
        {
            let mut data = self.data();
            for (name, entry) in cookies {
                if name.is_empty() || entry.value.is_empty() {
                    continue;
                }
                data.cookies.entry(name).or_insert(entry);
                changed = true;
            }
            for (key, value) in storage {
                data.storage.entry(key).or_insert(value);
                changed = true;
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    /// 覆盖式写入 Cookie（用户变量显式同步场景，对齐桌面端
    /// storePluginCookie 的 localStorage 覆写语义：新值必须生效）。
    pub fn upsert_cookies(&self, cookies: HashMap<String, CookieEntry>) {
        let mut changed = false;
        {
            let mut data = self.data();
            for (name, entry) in cookies {
                if name.is_empty() || entry.value.is_empty() {
                    continue;
                }
                data.cookies.insert(name, entry);
                changed = true;
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    pub fn cookie_snapshot(&self) -> HashMap<String, CookieEntry> {
        self.data().cookies.clone()
    }

    pub fn storage_snapshot(&self) -> HashMap<String, String> {
        self.data().storage.clone()
    }
}

/// 后台防抖落盘线程：
/// 1. 等待 dirty；置位后等待至多 `PERSIST_DEBOUNCE` 合并连续突变；
/// 2. 清理 dirty 并在锁内记录目标 generation，再取数据快照（避免丢写窗口）；
/// 3. 落盘完成后更新 persisted 并 notify_all，唤醒 flush；
/// 4. stop 置位且无待写内容后退出；Drop 前会强制把最后一轮 dirty 写完。
fn spawn_persister(
    path: std::path::PathBuf,
    data: Arc<Mutex<PluginStoreData>>,
    state: Arc<(Mutex<PersistState>, Condvar)>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("plugin-store-persist".to_string())
        .spawn(move || loop {
            let (generation, snapshot) = {
                let mut st = state.0.lock().unwrap_or_else(|e| e.into_inner());
                while !st.dirty && !st.stop {
                    st = state.1.wait(st).unwrap_or_else(|e| e.into_inner());
                }
                if !st.dirty && st.stop {
                    break;
                }
                // 防抖窗口：期间的新突变继续累积（不阻塞 flush；flush 等的是落盘完成）
                if !st.stop {
                    let until = Instant::now() + PERSIST_DEBOUNCE;
                    while st.dirty {
                        let now = Instant::now();
                        if now >= until {
                            break;
                        }
                        let (guard, _) = state
                            .1
                            .wait_timeout(st, until.saturating_duration_since(now))
                            .unwrap_or_else(|e| e.into_inner());
                        st = guard;
                    }
                }
                // 先清 dirty 并记录 generation，再放锁取快照：
                // 此后的任何突变都会重新置 dirty 并使 generation > target，进入下一轮。
                let target = st.generation;
                st.dirty = false;
                drop(st);
                let snapshot = data.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (target, snapshot)
            };
            write_snapshot(&path, &snapshot);
            let mut st = state.0.lock().unwrap_or_else(|e| e.into_inner());
            st.persisted = st.persisted.max(generation);
            state.1.notify_all();
        })
}

impl Drop for PluginStore {
    fn drop(&mut self) {
        {
            let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            st.stop = true;
        }
        self.state.1.notify_all();
        if let Some(handle) = self.persister.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_roundtrip_and_domain_match() {
        let store = PluginStore::load(None);
        assert!(store.set_cookie("https://www.bilibili.com/x", "SESSDATA", "abc123", None));
        assert!(store.set_cookie("https://api.kugou.com/v1", "kg_token", "xyz", None));

        // 同 host 命中
        let header = store.cookie_header_for_url("https://www.bilibili.com/foo");
        assert!(header.contains("SESSDATA=abc123"));
        assert!(!header.contains("kg_token"));
        // api.bilibili.com 与 www.bilibili.com 互不为子域，不命中
        let api = store.cookie_header_for_url("https://api.bilibili.com/foo");
        assert!(!api.contains("SESSDATA"));

        let bili = store.cookie_header_for_domain("bilibili");
        assert!(bili.contains("SESSDATA=abc123"));
        assert!(!bili.contains("kg_token"));
    }

    #[test]
    fn cookie_domain_boundary_blocks_leak_and_injection() {
        let store = PluginStore::load(None);
        assert!(store.set_cookie("https://y.qq.com/x", "uin", "123", None));
        // 子域可带 Cookie
        assert!(store
            .cookie_header_for_url("https://i.y.qq.com/")
            .contains("uin=123"));
        // 后缀拼接域名不能拿到 Cookie（旧双向 substring 匹配会外泄）
        assert!(!store
            .cookie_header_for_url("https://evil-qq.com/")
            .contains("uin"));
        assert!(!store
            .cookie_header_for_url("https://y.qq.com.evil.com/")
            .contains("uin"));
        // 父域也不应反向命中（Cookie 只属于 y.qq.com 域）
        assert!(!store
            .cookie_header_for_url("https://qq.com/")
            .contains("uin"));
        // domain 必须与请求 host 同域/父域，跨站写入被拒绝
        assert!(!store.set_cookie("https://evil.com/", "sid", "x", Some("qq.com")));
        assert!(store.set_cookie(
            "https://www.bilibili.com/",
            "buvid3",
            "x",
            Some(".bilibili.com")
        ));
        assert!(store
            .cookie_header_for_url("https://api.bilibili.com/")
            .contains("buvid3=x"));
    }

    #[test]
    fn upsert_cookies_overwrites_existing_value() {
        let store = PluginStore::load(None);
        assert!(store.set_cookie("https://www.bilibili.com/x", "SESSDATA", "old_value", None));
        // import_local 补缺：同名字段不覆盖
        let mut m = HashMap::new();
        m.insert(
            "SESSDATA".to_string(),
            CookieEntry {
                value: "new_value".to_string(),
                domain: "bilibili.com".to_string(),
            },
        );
        store.import_local(m.clone(), HashMap::new());
        assert!(store
            .cookie_header_for_domain("bilibili")
            .contains("old_value"));
        // upsert_cookies 覆盖：新值必须生效（用户变量显式同步语义）
        store.upsert_cookies(m);
        let header = store.cookie_header_for_domain("bilibili");
        assert!(header.contains("SESSDATA=new_value"));
        assert!(!header.contains("old_value"));
        // 空值不写入
        let mut empty = HashMap::new();
        empty.insert(
            "buvid3".to_string(),
            CookieEntry {
                value: String::new(),
                domain: "bilibili.com".to_string(),
            },
        );
        store.upsert_cookies(empty);
        assert!(!store
            .cookie_header_for_domain("bilibili")
            .contains("buvid3"));
    }

    #[test]
    fn capture_set_cookies_parses_attributes() {
        let store = PluginStore::load(None);
        store.capture_set_cookies(
            "https://y.qq.com/api",
            &[
                "uin=12345; Path=/; Domain=.qq.com; HttpOnly".to_string(),
                "qqmusic_key=QK_; expires=Fri, 01-Jan-2027".to_string(),
                "invalid".to_string(),
            ],
        );
        // capture 使用响应 URL 的 host（y.qq.com）作为 domain
        let header = store.cookie_header_for_url("https://y.qq.com/");
        assert!(header.contains("uin=12345"));
        assert!(header.contains("qqmusic_key=QK"));
    }

    #[test]
    fn storage_ops() {
        let store = PluginStore::load(None);
        store.storage_set("plugin-a/state", "{\"v\":1}");
        assert_eq!(
            store.storage_get("plugin-a/state").as_deref(),
            Some("{\"v\":1}")
        );
        store.storage_remove("plugin-a/state");
        assert!(store.storage_get("plugin-a/state").is_none());
    }

    #[test]
    fn import_local_keeps_rust_entries() {
        let store = PluginStore::load(None);
        store.set_cookie("https://a.com/", "k", "rust", None);
        let mut cookies = HashMap::new();
        cookies.insert(
            "k".to_string(),
            CookieEntry {
                value: "local".to_string(),
                domain: "a.com".to_string(),
            },
        );
        cookies.insert(
            "new".to_string(),
            CookieEntry {
                value: "v".to_string(),
                domain: "b.com".to_string(),
            },
        );
        store.import_local(cookies, HashMap::new());
        // Rust 侧已有条目优先
        assert_eq!(store.cookie_header_for_url("https://a.com/"), "k=rust");
        // 仅补缺的新条目
        assert_eq!(store.cookie_header_for_url("https://b.com/"), "new=v");
    }

    #[test]
    fn persist_debounces_to_disk_and_flushes() {
        let dir = std::env::temp_dir().join(format!("xy_store_debounce_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugin_host_store.json");
        {
            let store = PluginStore::load(Some(path.clone()));
            store.storage_set("a", "1");
            store.set_cookie("https://x.com/", "c", "v", None);
            store.flush();
        }
        // Drop 兜底落盘
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed: PluginStoreData = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.storage.get("a").map(|s| s.as_str()), Some("1"));
        assert_eq!(parsed.cookies.get("c").map(|c| c.value.as_str()), Some("v"));
        // reload 可读回
        let store2 = PluginStore::load(Some(path));
        assert_eq!(store2.storage_get("a").as_deref(), Some("1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
