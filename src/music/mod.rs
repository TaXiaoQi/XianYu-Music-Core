pub mod auth;
pub mod cover_url; // 封面 URL 纯函数单点实现（网易 picId 加密 / 酷我封面尺寸归一）
pub mod covers; // 实现
pub mod cue; // 实现
pub mod files; // 实现
pub mod library; // 实现
pub mod library_platform; // 本地音乐文件管理的平台能力矩阵（目录授权/扫描/删除/排序单一事实源）
pub mod lx_catalog;
pub mod match_norm; // 歌名/歌手匹配归一化三类规则单点实现
pub mod lx_recommend_sheets;
pub mod lx_search;
pub mod lx_toplist;
pub mod lyric_fetcher;
pub mod lyric_formats;
pub mod lyric_line;
pub mod media_platform;
pub mod lyrics; // 实现
pub mod palette;
pub mod playlist_fetcher;
pub mod playlist_link; // 歌单分享链接规范化单点实现
pub mod playlist_sort; // 歌单歌曲排序档位单点实现（Mobile _PlaylistSort / Desktop PlaylistSortMode 收敛）
pub mod playlist_sync_ops; // v2 歌单同步 ops 应用单点实现
pub mod sync_song_hash; // 歌单同步 song_hash 回退式比较键单点实现
pub mod quality; // 音质梯子/别名/降级映射单点实现
pub mod recommend; // 每日推荐算法 DSL 模型与纯函数执行单点实现
pub mod removal; // 曲库移除三档语义/移除计划/回收站（三端共用，平台差异留端侧）
pub mod scanner; // 实现
pub mod tags; // 实现
pub mod mv_id; // 歌曲信息 MV 标识键序表/判定单点实现（Mobile _kMvIdKeys / Desktop MV_ID_KEYS 收敛）
pub mod types; // 实现
pub mod url_resolver;
pub mod local_first; // 播放本地优先决策单点（Mobile player_provider 本地优先总闸 / Desktop prepareOnlinePlayback 收敛）
pub mod utils; // 实现
