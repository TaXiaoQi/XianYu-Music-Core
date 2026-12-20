//! 歌单歌曲排序档位单点实现（防漂移）。
//!
//! 收敛两端实现：
//! - Mobile：`XianYu-Music-Mobile/lib/pages/playlist/playlists_page.songs.dart`
//!   `_PlaylistSort`（custom/titleAsc/.../addedAtDesc）+ `_playlistSortCompare`。
//! - Desktop：`src/services/storage/playerStorage.ts` `PlaylistSortMode`
//!   （custom/title/name/artist/added_at/added_at_asc）+
//!   `src/features/library/viewSortOrdering.ts` `orderPathsBySortMode`。
//!
//! 两端持久化同 key：`player_playlist_sort_mode`（Mobile 端存枚举 name，
//! 桌面端存 mode 字符串；`parse_pref` / `parse_desktop_mode` 各自解析）。
//!
//! ## 与两端现状的逐条对齐（以 Mobile 实现为基准，差异如实记录）
//!
//! 1. 文本比较序（locale 方案）：Core 采用 **小写化后按 Unicode 码点比较**
//!    （`to_lowercase` + char 码点序），与 Mobile Dart `toLowerCase()` +
//!    `compareTo`（UTF-16 码元序，BMP 内等价码点序）一致。桌面端为
//!    `localeCompare(x, 'zh-CN')`（ICU 拼音/声调序），对含中文的文本两端
//!    顺序**有意不同**（桌面：中文按拼音穿插在字母间；Mobile/Core：中文
//!    按码点排在 ASCII 之后）。Core 不引入 ICU/pinyin 依赖，选择与移动端
//!    现状一致的码点序；桌面端维持 zh-CN localeCompare，属已知分叉，
//!    fixture 的共享向量全部使用拼音序与码点序一致的样本（纯 ASCII /
//!    同首字符中文），分歧样本不入共享向量。
//! 2. `Title` 档字段回退链：Mobile 直接取 `ImportedSong.title`（非空必填）；
//!    桌面为 `song?.title || song?.name || ''`。Core 取 **`title` 空时回退
//!    `name`**（桌面语义是 Mobile 的超集；Mobile title 必填时两者等价）。
//! 3. `Name` 档字段：Mobile 取 `path` 的文件名基名（先按 `/` 再按 `\` 切）；
//!    桌面取歌曲元数据 `song.name` 字段。Core 同时提供两个键：比较器走
//!    **path 基名**（Mobile 语义），桌面端测试侧须保证向量样本满足
//!    `name == file_base_name(path)` 才可与桌面实现对齐。
//! 4. `Artist` 档：两端一致，空串兜底 + 小写化比较。
//! 5. `AddedAt` 档空值语义：Mobile **无时间戳恒沉底（不随方向翻转）**；
//!    桌面 `|| 0` 当 0 参与排序（desc 时沉顶）。Core 取 Mobile 语义
//!    （null 恒沉底）；桌面端测试侧空值样本走 `mobile_only` 分节。
//! 6. 方向：Mobile 全档带方向（文本档默认升序、addedAt 默认新→旧）；
//!    桌面歌单 UI 仅暴露文本档升序与 added_at 双向。Core 提供全矩阵
//!    （dimension × dir），端上按各自 UI 取子集。

/// 排序维度档（下拉维度；custom 无方向语义）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortDimension {
    Custom,
    Title,
    Name,
    Artist,
    AddedAt,
}

/// 排序方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortDir {
    Asc,
    Desc,
}

/// 完整排序档位（对齐 Mobile `_PlaylistSort` 九档枚举；也是
/// `player_playlist_sort_mode` key 下 Mobile 端的持久化值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaylistSort {
    Custom,
    TitleAsc,
    TitleDesc,
    NameAsc,
    NameDesc,
    ArtistAsc,
    ArtistDesc,
    AddedAtAsc,
    AddedAtDesc,
}

impl PlaylistSort {
    /// Mobile 端 SharedPreferences 解析（按枚举 name 精确匹配）。
    pub fn parse_pref(v: &str) -> Option<PlaylistSort> {
        Some(match v {
            "custom" => PlaylistSort::Custom,
            "titleAsc" => PlaylistSort::TitleAsc,
            "titleDesc" => PlaylistSort::TitleDesc,
            "nameAsc" => PlaylistSort::NameAsc,
            "nameDesc" => PlaylistSort::NameDesc,
            "artistAsc" => PlaylistSort::ArtistAsc,
            "artistDesc" => PlaylistSort::ArtistDesc,
            "addedAtAsc" => PlaylistSort::AddedAtAsc,
            "addedAtDesc" => PlaylistSort::AddedAtDesc,
            _ => return None,
        })
    }

    /// 桌面端 `PlaylistSortMode` 字符串 → 完整档位。
    /// `added_at` 即桌面默认「新→旧」（desc），`added_at_asc` 为旧→新；
    /// 桌面文本档仅升序。
    pub fn parse_desktop_mode(v: &str) -> Option<PlaylistSort> {
        Some(match v {
            "custom" => PlaylistSort::Custom,
            "title" => PlaylistSort::TitleAsc,
            "name" => PlaylistSort::NameAsc,
            "artist" => PlaylistSort::ArtistAsc,
            "added_at" => PlaylistSort::AddedAtDesc,
            "added_at_asc" => PlaylistSort::AddedAtAsc,
            _ => return None,
        })
    }

    /// 桌面端 mode 字符串（仅 Asc/Custom 档可逆映射，Desc 档桌面无对应值）。
    pub fn desktop_mode(self) -> Option<&'static str> {
        Some(match self {
            PlaylistSort::Custom => "custom",
            PlaylistSort::TitleAsc => "title",
            PlaylistSort::NameAsc => "name",
            PlaylistSort::ArtistAsc => "artist",
            PlaylistSort::AddedAtAsc => "added_at_asc",
            PlaylistSort::AddedAtDesc => "added_at",
            _ => return None,
        })
    }

    /// Mobile 枚举 name（持久化值）。
    pub fn pref_name(self) -> &'static str {
        match self {
            PlaylistSort::Custom => "custom",
            PlaylistSort::TitleAsc => "titleAsc",
            PlaylistSort::TitleDesc => "titleDesc",
            PlaylistSort::NameAsc => "nameAsc",
            PlaylistSort::NameDesc => "nameDesc",
            PlaylistSort::ArtistAsc => "artistAsc",
            PlaylistSort::ArtistDesc => "artistDesc",
            PlaylistSort::AddedAtAsc => "addedAtAsc",
            PlaylistSort::AddedAtDesc => "addedAtDesc",
        }
    }

    pub fn dimension(self) -> SortDimension {
        match self {
            PlaylistSort::Custom => SortDimension::Custom,
            PlaylistSort::TitleAsc | PlaylistSort::TitleDesc => SortDimension::Title,
            PlaylistSort::NameAsc | PlaylistSort::NameDesc => SortDimension::Name,
            PlaylistSort::ArtistAsc | PlaylistSort::ArtistDesc => SortDimension::Artist,
            PlaylistSort::AddedAtAsc | PlaylistSort::AddedAtDesc => SortDimension::AddedAt,
        }
    }

    pub fn is_desc(self) -> bool {
        matches!(
            self,
            PlaylistSort::TitleDesc
                | PlaylistSort::NameDesc
                | PlaylistSort::ArtistDesc
                | PlaylistSort::AddedAtDesc
        )
    }

    /// 维度档 + 方向 → 完整档位（自定义档无方向）。
    pub fn from_dimension(dim: SortDimension, asc: bool) -> PlaylistSort {
        match (dim, asc) {
            (SortDimension::Custom, _) => PlaylistSort::Custom,
            (SortDimension::Title, true) => PlaylistSort::TitleAsc,
            (SortDimension::Title, false) => PlaylistSort::TitleDesc,
            (SortDimension::Name, true) => PlaylistSort::NameAsc,
            (SortDimension::Name, false) => PlaylistSort::NameDesc,
            (SortDimension::Artist, true) => PlaylistSort::ArtistAsc,
            (SortDimension::Artist, false) => PlaylistSort::ArtistDesc,
            (SortDimension::AddedAt, true) => PlaylistSort::AddedAtAsc,
            (SortDimension::AddedAt, false) => PlaylistSort::AddedAtDesc,
        }
    }
}

/// 参与排序的歌曲最小字段视图（端上映射：
/// Mobile `ImportedSong` / 桌面 `Song`）。
#[derive(Debug, Clone, Copy)]
pub struct SortSong<'a> {
    /// 歌曲名（Mobile `title`；桌面 `title || name || ''` 已在端上归一，
    /// Core 侧再做空值回退）。
    pub title: &'a str,
    /// 桌面 `song.name` 元数据字段（Mobile 无对应字段时传基名同值）。
    pub name: &'a str,
    pub artist: &'a str,
    /// 文件路径/URI（Name 档取基名）。
    pub path: &'a str,
    /// 添加时间毫秒时间戳；None = 旧数据无时间戳（恒沉底）。
    pub added_at_ms: Option<i64>,
}

/// 路径文件名基名：先按 `/` 取末段，含 `\` 再按 `\` 取末段
/// （对齐 Mobile `base()`）。
pub fn file_base_name(path: &str) -> &str {
    let mut v = match path.rfind('/') {
        Some(i) => &path[i + 1..],
        None => path,
    };
    if v.contains('\\') {
        if let Some(i) = v.rfind('\\') {
            v = &v[i + 1..];
        }
    }
    v
}

/// 小写化后按 Unicode 码点比较（对齐 Dart `compareTo` 的 BMP 语义；
/// 桌面 zh-CN localeCompare 属已知分叉，见模块注释）。
fn cmp_text_lower(a: &str, b: &str) -> std::cmp::Ordering {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    al.cmp(&bl)
}

/// Title 档排序键：`title` 空时回退 `name`（桌面超集语义），再兜底 `''`。
fn title_key<'a>(s: &'a SortSong<'a>) -> &'a str {
    if s.title.is_empty() {
        s.name
    } else {
        s.title
    }
}

/// 单档比较器（对齐 Mobile `_playlistSortCompare`）。
///
/// - `Custom` 返回 `Equal`：调用方须用 **稳定排序** 保持自定义原序。
/// - 文本档：小写码点序，desc 取反。
/// - `AddedAt`：null 恒沉底（不随方向翻转）；时间相等返回 `Equal`。
pub fn playlist_sort_compare(sort: PlaylistSort, a: &SortSong, b: &SortSong) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let desc = sort.is_desc();
    match sort.dimension() {
        SortDimension::Custom => Ordering::Equal,
        SortDimension::Title => {
            let c = cmp_text_lower(title_key(a), title_key(b));
            if desc {
                c.reverse()
            } else {
                c
            }
        }
        SortDimension::Artist => {
            let c = cmp_text_lower(a.artist, b.artist);
            if desc {
                c.reverse()
            } else {
                c
            }
        }
        SortDimension::Name => {
            let c = cmp_text_lower(file_base_name(a.path), file_base_name(b.path));
            if desc {
                c.reverse()
            } else {
                c
            }
        }
        SortDimension::AddedAt => {
            let aa = a.added_at_ms;
            let bb = b.added_at_ms;
            // null 恒沉底（不随方向翻转）；有值部分按方向比较

            match (aa, bb) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(x), Some(y)) => {
                    if desc {
                        y.cmp(&x)
                    } else {
                        x.cmp(&y)
                    }
                }
            }
        }
    }
}

/// 稳定排序便捷入口：按档位重排索引副本（自定义档原样返回；
/// 端上传入自身列表序的原索引即可）。
pub fn sort_indices(sort: PlaylistSort, songs: &[SortSong]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..songs.len()).collect();
    idx.sort_by(|&i, &j| playlist_sort_compare(sort, &songs[i], &songs[j]));
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn song(title: &str, artist: &str, path: &str, added: Option<i64>) -> SortSong<'static> {
        // 泄漏以简化测试构造（测试输入均为 'static 字面量场景）
        SortSong {
            title: Box::leak(title.to_string().into_boxed_str()),
            name: Box::leak(file_base_name(path).to_string().into_boxed_str()),
            artist: Box::leak(artist.to_string().into_boxed_str()),
            path: Box::leak(path.to_string().into_boxed_str()),
            added_at_ms: added,
        }
    }

    #[test]
    fn parse_roundtrip() {
        for s in [
            PlaylistSort::Custom,
            PlaylistSort::TitleAsc,
            PlaylistSort::TitleDesc,
            PlaylistSort::NameAsc,
            PlaylistSort::NameDesc,
            PlaylistSort::ArtistAsc,
            PlaylistSort::ArtistDesc,
            PlaylistSort::AddedAtAsc,
            PlaylistSort::AddedAtDesc,
        ] {
            assert_eq!(PlaylistSort::parse_pref(s.pref_name()), Some(s));
        }
        assert_eq!(PlaylistSort::parse_pref("bogus"), None);
        assert_eq!(
            PlaylistSort::parse_desktop_mode("added_at"),
            Some(PlaylistSort::AddedAtDesc)
        );
        assert_eq!(
            PlaylistSort::parse_desktop_mode("added_at_asc"),
            Some(PlaylistSort::AddedAtAsc)
        );
        assert_eq!(
            PlaylistSort::parse_desktop_mode("title"),
            Some(PlaylistSort::TitleAsc)
        );
        assert_eq!(PlaylistSort::parse_desktop_mode("bogus"), None);
        assert_eq!(
            PlaylistSort::AddedAtAsc.desktop_mode(),
            Some("added_at_asc")
        );
        assert_eq!(PlaylistSort::TitleDesc.desktop_mode(), None);
    }

    #[test]
    fn dimension_roundtrip() {
        for dim in [
            SortDimension::Custom,
            SortDimension::Title,
            SortDimension::Name,
            SortDimension::Artist,
            SortDimension::AddedAt,
        ] {
            for asc in [true, false] {
                let s = PlaylistSort::from_dimension(dim, asc);
                assert_eq!(s.dimension(), dim);
                if dim != SortDimension::Custom {
                    assert_eq!(s.is_desc(), !asc);
                } else {
                    assert!(!s.is_desc());
                }
                if dim != SortDimension::Custom {
                    assert_eq!(PlaylistSort::from_dimension(dim, !asc).dimension(), dim);
                }
            }
        }
        assert_eq!(
            PlaylistSort::from_dimension(SortDimension::Custom, false),
            PlaylistSort::Custom
        );
    }

    #[test]
    fn base_name() {
        assert_eq!(file_base_name("a/b/c.mp3"), "c.mp3");
        assert_eq!(file_base_name("a\\b\\c.mp3"), "c.mp3");
        assert_eq!(file_base_name("a/b\\d.mp3"), "d.mp3");
        assert_eq!(file_base_name("plain.mp3"), "plain.mp3");
    }

    #[test]
    fn text_cases_case_insensitive() {
        let a = song("Alpha", "X", "a/alpha.mp3", Some(1));
        let b = song("alpha", "Y", "b/alpha.mp3", Some(2));
        assert_eq!(
            playlist_sort_compare(PlaylistSort::TitleAsc, &a, &b),
            Ordering::Equal
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::TitleDesc, &a, &b),
            Ordering::Equal
        );
    }

    #[test]
    fn title_fallback_to_name() {
        let a = song("", "X", "a/namae.mp3", None);
        let b = song("B", "Y", "b/b.mp3", None);
        assert_eq!(
            playlist_sort_compare(PlaylistSort::TitleAsc, &a, &b),
            Ordering::Greater
        );
    }

    #[test]
    fn name_uses_path_basename() {
        let a = song("T1", "X", "dir9/zeta.mp3", None);
        let b = song("T2", "Y", "dir1/alpha.mp3", None);
        assert_eq!(
            playlist_sort_compare(PlaylistSort::NameAsc, &a, &b),
            Ordering::Greater
        );
    }

    #[test]
    fn added_at_null_sinks_bottom_both_directions() {
        let none = song("A", "", "a.mp3", None);
        let early = song("B", "", "b.mp3", Some(100));
        let late = song("C", "", "c.mp3", Some(200));
        assert_eq!(
            playlist_sort_compare(PlaylistSort::AddedAtAsc, &none, &early),
            Ordering::Greater
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::AddedAtDesc, &none, &early),
            Ordering::Greater
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::AddedAtAsc, &none, &none),
            Ordering::Equal
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::AddedAtAsc, &early, &late),
            Ordering::Less
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::AddedAtDesc, &early, &late),
            Ordering::Greater
        );
    }

    #[test]
    fn custom_is_stable_noop() {
        let a = song("A", "", "a.mp3", None);
        let b = song("B", "", "b.mp3", None);
        assert_eq!(
            playlist_sort_compare(PlaylistSort::Custom, &a, &b),
            Ordering::Equal
        );
        let songs = [b, a];
        assert_eq!(sort_indices(PlaylistSort::Custom, &songs), vec![0, 1]);
    }

    #[test]
    fn artist_sort_with_empty() {
        let a = song("T", "", "a.mp3", None);
        let b = song("T", "bb", "b.mp3", None);
        assert_eq!(
            playlist_sort_compare(PlaylistSort::ArtistAsc, &a, &b),
            Ordering::Less
        );
        assert_eq!(
            playlist_sort_compare(PlaylistSort::ArtistDesc, &a, &b),
            Ordering::Greater
        );
    }

    #[test]
    fn sort_indices_orders() {
        let songs = [
            song("c", "", "x/c.mp3", None),
            song("a", "", "x/a.mp3", None),
            song("B", "", "x/b.mp3", None),
        ];
        assert_eq!(sort_indices(PlaylistSort::TitleAsc, &songs), vec![1, 2, 0]);
        assert_eq!(sort_indices(PlaylistSort::TitleDesc, &songs), vec![0, 2, 1]);
    }
}
