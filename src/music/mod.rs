//! 音乐领域模块。子模块按能力 feature 裁剪：
//! - 始终可用：`match_norm` / `recommend` / `sync_song_hash`（服务端纯契约）
//! - `music_base`：类型/工具/歌词字节解码/HTTP 文本/封面 URL/规则映射
//! - `music_tags`：音频标签读写
//! - `music_library`：本地曲库/扫描/封面/回收站/云盘元数据/远端库扫描
//! - `music_lyrics`：歌词解析/编码/抓取
//! - `music_online`：在线音源（LX 搜索/榜单/歌单导入/直链解析/登录）

// ---- 纯契约（始终编译） ----
pub mod match_norm; // 歌名/歌手匹配归一化三类规则单点实现
pub mod recommend; // 每日推荐算法 DSL 模型与纯函数执行单点实现
pub mod recommend_match; // 发行时间解析与猜你喜欢匹配规则单点实现
pub mod sync_song_hash; // 歌单同步 song_hash 回退式比较键单点实现

// ---- music_base ----
#[cfg(feature = "music_base")]
pub mod cover_url; // 封面 URL 纯函数单点实现（网易 picId 加密 / 酷我封面尺寸归一）
#[cfg(feature = "music_base")]
pub mod http_text; // 共享文本抓取/HTML 实体解码/歌词字节解码底座
#[cfg(feature = "music_base")]
pub mod library_platform; // 本地音乐文件管理的平台能力矩阵（目录授权/扫描/删除/排序单一事实源）
#[cfg(feature = "music_base")]
pub mod local_first; // 播放本地优先决策单点
#[cfg(feature = "music_base")]
pub mod lyrics_codec; // 歌词文件字节流编码探测（UTF-8/BOM/GBK/Big5/Shift_JIS/EUC-KR）
#[cfg(feature = "music_base")]
pub mod media_platform; // 音乐平台文本识别
#[cfg(feature = "music_base")]
pub mod mv_id; // 歌曲信息 MV 标识键序表/判定单点实现
#[cfg(feature = "music_base")]
pub mod playlist_link; // 歌单分享链接规范化单点实现
#[cfg(feature = "music_base")]
pub mod playlist_sort; // 歌单歌曲排序档位单点实现
#[cfg(feature = "music_base")]
pub mod playlist_sync_ops; // v2 歌单同步 ops 应用单点实现
#[cfg(feature = "music_base")]
pub mod quality; // 音质梯子/别名/降级映射单点实现
#[cfg(feature = "music_base")]
pub mod types;
#[cfg(feature = "music_base")]
pub mod utils;

// ---- music_tags ----
#[cfg(feature = "music_tags")]
pub mod tags;

// ---- music_library ----
#[cfg(feature = "music_library")]
pub mod cloud_meta; // 云端音频头部元数据预探（封面/歌词/时长索引）
#[cfg(all(feature = "music_library", feature = "database"))]
pub mod cover_index;
#[cfg(feature = "music_library")]
pub mod covers;
#[cfg(feature = "music_library")]
pub mod cue;
#[cfg(feature = "music_library")]
pub mod files;
#[cfg(feature = "music_library")]
pub mod library;
#[cfg(feature = "music_library")]
pub mod library_snapshot;
#[cfg(feature = "music_library")]
pub mod palette;
#[cfg(feature = "music_library")]
pub mod remote_scanner; // 远端 WebDAV 库扫描/同步（依赖 remote 存储 + music 领域）
#[cfg(feature = "music_library")]
pub mod removal; // 曲库移除三档语义/移除计划/回收站（三端共用，平台差异留端侧）
#[cfg(feature = "music_library")]
pub mod scanner;
#[cfg(feature = "music_library")]
pub mod storage_manager; // 存储空间分类统计与清理（三端共用）

// ---- music_lyrics ----
#[cfg(feature = "music_lyrics")]
pub mod lyric_fetcher;
#[cfg(feature = "music_lyrics")]
pub mod lyric_formats;
#[cfg(feature = "music_lyrics")]
pub mod lyric_line;
#[cfg(feature = "music_lyrics")]
pub mod lyrics;

// ---- music_online ----
#[cfg(feature = "music_online")]
pub mod auth;
#[cfg(feature = "music_online")]
pub mod lx_catalog;
#[cfg(feature = "music_online")]
pub mod lx_recommend_sheets;
#[cfg(feature = "music_online")]
pub mod lx_search;
#[cfg(feature = "music_online")]
pub mod lx_toplist;
#[cfg(feature = "music_online")]
pub mod playlist_fetcher;
#[cfg(feature = "music_online")]
pub mod url_resolver;
