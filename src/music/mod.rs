#[cfg(feature = "full")]
pub mod auth;
#[cfg(feature = "full")]
pub mod cloud_meta; // 云端音频头部元数据预探（封面/歌词/时长索引）
#[cfg(feature = "full")]
pub mod cover_url; // 封面 URL 纯函数单点实现（网易 picId 加密 / 酷我封面尺寸归一）
#[cfg(feature = "full")]
pub mod covers;
#[cfg(feature = "full")]
pub mod cue;
#[cfg(feature = "full")]
pub mod files;
#[cfg(feature = "full")]
pub mod library;
#[cfg(feature = "full")]
pub mod library_platform; // 本地音乐文件管理的平台能力矩阵（目录授权/扫描/删除/排序单一事实源）
#[cfg(feature = "full")]
pub mod local_first; // 播放本地优先决策单点（Mobile player_provider 本地优先总闸 / Desktop prepareOnlinePlayback 收敛）
#[cfg(feature = "full")]
pub mod lx_catalog;
#[cfg(feature = "full")]
pub mod lx_recommend_sheets;
#[cfg(feature = "full")]
pub mod lx_search;
#[cfg(feature = "full")]
pub mod lx_toplist;
#[cfg(feature = "full")]
pub mod lyric_fetcher;
#[cfg(feature = "full")]
pub mod lyric_formats;
#[cfg(feature = "full")]
pub mod lyric_line;
#[cfg(feature = "full")]
pub mod lyrics;
pub mod match_norm; // 歌名/歌手匹配归一化三类规则单点实现
#[cfg(feature = "full")]
pub mod media_platform;
#[cfg(feature = "full")]
pub mod mv_id; // 歌曲信息 MV 标识键序表/判定单点实现（Mobile _kMvIdKeys / Desktop MV_ID_KEYS 收敛）
#[cfg(feature = "full")]
pub mod palette;
#[cfg(feature = "full")]
pub mod playlist_fetcher;
#[cfg(feature = "full")]
pub mod playlist_link; // 歌单分享链接规范化单点实现
#[cfg(feature = "full")]
pub mod playlist_sort; // 歌单歌曲排序档位单点实现（Mobile _PlaylistSort / Desktop PlaylistSortMode 收敛）
#[cfg(feature = "full")]
pub mod playlist_sync_ops; // v2 歌单同步 ops 应用单点实现
#[cfg(feature = "full")]
pub mod quality; // 音质梯子/别名/降级映射单点实现
pub mod recommend; // 每日推荐算法 DSL 模型与纯函数执行单点实现
#[cfg(feature = "full")]
pub mod remote_scanner; // 远端 WebDAV 库扫描/同步（依赖 remote 存储与 music 领域）
#[cfg(feature = "full")]
pub mod removal; // 曲库移除三档语义/移除计划/回收站（三端共用，平台差异留端侧）
#[cfg(feature = "full")]
pub mod scanner;
pub mod sync_song_hash; // 歌单同步 song_hash 回退式比较键单点实现
#[cfg(feature = "full")]
pub mod tags;
#[cfg(feature = "full")]
pub mod types;
#[cfg(feature = "full")]
pub mod url_resolver;
#[cfg(feature = "full")]
pub mod utils;
