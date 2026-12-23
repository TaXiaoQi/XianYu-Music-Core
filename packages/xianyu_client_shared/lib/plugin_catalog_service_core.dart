import 'dart:convert';

import 'package:shared_preferences/shared_preferences.dart';

import 'client_hooks.dart';
import 'host_sheet_import.dart';
import 'json_safe.dart';
import 'lx_plugin_gate.dart';
import 'plugin_catalog_core.dart';
import 'plugin_host_fallback.dart';
import 'plugin_models.dart';

/// PluginEngine 对目录服务暴露的最小能力接口。
abstract interface class PluginCatalogEngineAdapter {
  Future<Map<String, dynamic>?> ensureLoaded(PluginSource source);
  Map<String, dynamic>? metadataOf(String pluginId);
  Future<dynamic> call(
    String pluginId,
    String method,
    List<dynamic> args, {
    int timeoutMs,
  });
  Future<List<PluginSource>> loadSources();
}

/// 以回调构造目录服务所需引擎适配器（各端只需注入引擎方法）。
class CallbackPluginCatalogEngineAdapter
    implements PluginCatalogEngineAdapter {
  CallbackPluginCatalogEngineAdapter({
    required Future<Map<String, dynamic>?> Function(PluginSource source)
    ensureLoaded,
    required Map<String, dynamic>? Function(String pluginId) metadataOf,
    required Future<dynamic> Function(
      String pluginId,
      String method,
      List<dynamic> args, {
      int timeoutMs,
    })
    call,
    required Future<List<PluginSource>> Function() loadSources,
  }) : _ensureLoaded = ensureLoaded,
       _metadataOf = metadataOf,
       _call = call,
       _loadSources = loadSources;

  final Future<Map<String, dynamic>?> Function(PluginSource source)
  _ensureLoaded;
  final Map<String, dynamic>? Function(String pluginId) _metadataOf;
  final Future<dynamic> Function(
    String pluginId,
    String method,
    List<dynamic> args, {
    int timeoutMs,
  })
  _call;
  final Future<List<PluginSource>> Function() _loadSources;

  @override
  Future<Map<String, dynamic>?> ensureLoaded(PluginSource source) =>
      _ensureLoaded(source);

  @override
  Map<String, dynamic>? metadataOf(String pluginId) => _metadataOf(pluginId);

  @override
  Future<dynamic> call(
    String pluginId,
    String method,
    List<dynamic> args, {
    int timeoutMs = 30000,
  }) => _call(pluginId, method, args, timeoutMs: timeoutMs);

  @override
  Future<List<PluginSource>> loadSources() => _loadSources();
}

const String pluginTopListCoverCacheKey = 'plugin.toplist_covers.v1';
const int pluginTopListCoverTtlMs = 7 * 24 * 60 * 60 * 1000;

Map<String, Map<String, dynamic>>? _topListCoverCache;
final Map<String, Future<String?>> _topListCoverInflight = {};

Future<Map<String, Map<String, dynamic>>> _loadTopListCoverCache() async {
  final cached = _topListCoverCache;
  if (cached != null) return cached;
  try {
    final prefs = await SharedPreferences.getInstance();
    final raw = prefs.getString(pluginTopListCoverCacheKey);
    if (raw != null && raw.isNotEmpty) {
      final decoded = jsonDecode(raw);
      if (decoded is Map) {
        _topListCoverCache = decoded.map<String, Map<String, dynamic>>(
          (k, v) => MapEntry(
            k.toString(),
            v is Map ? Map<String, dynamic>.from(v) : {},
          ),
        );
      }
    }
  } catch (e) {
    sharedLogDebug('plugin', '读取榜单封面缓存失败: $e');
  }
  return _topListCoverCache ??= {};
}

Future<void> _saveTopListCoverCache(
  Map<String, Map<String, dynamic>> cache,
) async {
  _topListCoverCache = cache;
  try {
    final now = DateTime.now().millisecondsSinceEpoch;
    cache.removeWhere(
      (_, v) => now - jsonInt(v['ts']) >= pluginTopListCoverTtlMs,
    );
    if (cache.length > 300) {
      final keys = cache.keys.toList()
        ..sort(
          (a, b) =>
              jsonInt(cache[a]!['ts']).compareTo(jsonInt(cache[b]!['ts'])),
        );
      for (final k in keys.take(cache.length - 300)) {
        cache.remove(k);
      }
    }
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(pluginTopListCoverCacheKey, jsonEncode(cache));
  } catch (e) {
    sharedLogDebug('plugin', '保存榜单封面缓存失败: $e');
  }
}

/// 插件目录核心服务（榜单/歌单/搜索/歌手/专辑/封面/导入兜底），
/// Mobile / Watch 共用同一份业务编排；端差异由 adapter 与构造参数注入。
class PluginCatalogCore {
  PluginCatalogCore({
    required this.engine,
    required this.sources,
    this.topListCoverFetchCap = 12,
  });

  final PluginCatalogEngineAdapter engine;
  final List<PluginSource> sources;
  final int topListCoverFetchCap;

  List<PluginSource> get musicFreeSources =>
      sources.where((s) => s.enabled && s.format.usesMfSandbox).toList();

  /// 已启用且覆盖榜单平台（wy/kg/kw/tx）的 LX 音源。
  List<PluginSource> get lxToplistSources => sources
      .where(
        (s) =>
            s.enabled &&
            s.format == PluginFormat.lx &&
            s.sources.toSet().intersection(const {
              'wy',
              'kg',
              'kw',
              'tx',
            }).isNotEmpty,
      )
      .toList();

  bool _hasEnabledPlatform(String platform) => hasEnabledLxPluginForPlatform(
    plugins: sources.map(
      (p) => LxPluginGateEntry(
        enabled: p.enabled,
        isLx: p.format == PluginFormat.lx,
        sources: p.sources,
        name: p.name,
      ),
    ),
    platform: platform,
    isQishuiSource: QishuiSheetImport.isQishuiSource,
  );

  // ==================== 基础调用 ====================

  Future<Set<String>> availableMethods(PluginSource source) async {
    await engine.ensureLoaded(source);
    final meta = engine.metadataOf(source.id);
    final list = meta?['_availableMethods'];
    if (list is List) return list.map((e) => e.toString()).toSet();
    return const {};
  }

  Future<dynamic> callPlugin(
    PluginSource source,
    String method,
    List<dynamic> args, {
    int timeoutMs = 30000,
  }) async {
    await engine.ensureLoaded(source);
    return engine.call(source.id, method, args, timeoutMs: timeoutMs);
  }

  Future<List<PluginSearchResult>> tryCallList(
    PluginSource source,
    String method,
    List<dynamic> args, {
    int limit = 100,
  }) async {
    final raw = await tryCallRawList(source, method, args);
    final mapped = raw
        .map((e) => mfItemToSearchResult(e, source))
        .where((r) => r.name.isNotEmpty)
        .toList();
    return mapped.length > limit ? mapped.sublist(0, limit) : mapped;
  }

  Future<dynamic> tryCallRaw(
    PluginSource source,
    String method,
    List<dynamic> args,
  ) async {
    try {
      return await callPlugin(source, method, args);
    } catch (e) {
      sharedLogWarn('plugin', '[catalog] ${source.name} $method 调用失败: $e');
      return null;
    }
  }

  Future<List<Map<String, dynamic>>> tryCallRawList(
    PluginSource source,
    String method,
    List<dynamic> args,
  ) async {
    try {
      final result = await callPlugin(source, method, args);
      final list = extractMfResultList(result);
      sharedLogDebug(
        'plugin',
        '[catalog] ${source.name} $method 返回 ${list.length} 条',
      );
      return list;
    } catch (e) {
      sharedLogWarn('plugin', '[catalog] ${source.name} $method 调用失败: $e');
      return const [];
    }
  }

  // ==================== 条目映射 ====================

  MfSheetItem toSheet(
    Map<String, dynamic> m,
    PluginSource source, {
    dynamic categoryTitle,
  }) {
    final id = (m['id'] ?? m['albumId'] ?? m['songId'] ?? m['musicId'] ?? '')
        .toString();
    return MfSheetItem(
      id: id,
      title: stripHtml(m['title'] ?? m['name'] ?? m['album'] ?? ''),
      artist: stripHtml(
        categoryTitle ?? m['artist'] ?? m['author'] ?? m['singer'] ?? '',
      ),
      coverUrl: extractCover(m),
      playCount: toInt(m['playCount'] ?? m['playcount'] ?? m['play_count']),
      trackCount: toInt(m['trackCount'] ?? m['trackcount'] ?? m['track_count']),
      platform: source.name,
      pluginId: source.id,
      isTopList: m['_isTopList'] == true,
      isAlbum: m['_isAlbum'] == true,
      raw: m,
    );
  }

  MfArtistItem toArtist(Map<String, dynamic> m, PluginSource source) {
    final id = (m['id'] ?? m['artistId'] ?? '').toString();
    return MfArtistItem(
      id: id,
      name: stripHtml(m['name'] ?? m['title'] ?? m['artist'] ?? ''),
      avatarUrl: extractAvatar(m),
      platform: source.name,
      pluginId: source.id,
      raw: m,
    );
  }

  MfAlbumItem toAlbum(Map<String, dynamic> m, PluginSource source) {
    final id = (m['id'] ?? m['albumId'] ?? m['albumMid'] ?? '').toString();
    return MfAlbumItem(
      id: id,
      name: stripHtml(m['title'] ?? m['name'] ?? m['album'] ?? ''),
      artist: extractArtistText(m),
      coverUrl: extractCover(m),
      platform: source.name,
      pluginId: source.id,
      raw: m,
    );
  }

  // ==================== 榜单 ====================

  Future<bool> supportsTopLists(PluginSource source) async {
    if (source.format == PluginFormat.lx) {
      return lxToplistSources.contains(source);
    }
    return (await availableMethods(source)).contains('getTopLists');
  }

  Future<List<MfSheetItem>> getTopLists(
    PluginSource source, {
    String? lxKey,
  }) async {
    if (source.format == PluginFormat.lx) {
      return _getLxTopLists(source, lxKey: lxKey);
    }
    try {
      final result = await callPlugin(source, 'getTopLists', []);
      if (result is! List) return const [];
      final items = <MfSheetItem>[];
      for (final category in result) {
        if (category is! Map) continue;
        final cat = jsonMap(category) ?? const <String, dynamic>{};
        final data = cat['data'];
        if (data is List && data.isNotEmpty) {
          for (final e in data) {
            if (e is! Map) continue;
            final m = Map<String, dynamic>.from(e);
            m['_isTopList'] = true;
            items.add(toSheet(m, source, categoryTitle: cat['title']));
          }
        } else {
          cat['_isTopList'] = true;
          items.add(toSheet(cat, source));
        }
      }
      return items;
    } catch (e) {
      sharedLogWarn('plugin', '[toplist] ${source.name} 获取榜单失败: $e');
      return const [];
    }
  }

  Future<List<MfSheetItem>> _getLxTopLists(
    PluginSource source, {
    String? lxKey,
  }) async {
    final keys = source.sources
        .where((k) => const {'wy', 'kg', 'kw', 'tx'}.contains(k))
        .where((k) => lxKey == null || k == lxKey)
        .toList();
    final groups = await lxToplistBoardsFallback(keys);
    final items = <MfSheetItem>[];
    for (final category in groups) {
      if (category is! Map) continue;
      final cat = jsonMap(category) ?? const <String, dynamic>{};
      final data = cat['data'];
      if (data is! List) continue;
      for (final e in data) {
        if (e is! Map) continue;
        final m = Map<String, dynamic>.from(e);
        m['_isTopList'] = true;
        final src = (m['source'] ?? '').toString();
        m['_lxSource'] = src.isNotEmpty
            ? src
            : (lxKey ?? (keys.length == 1 ? keys.first : ''));
        final desc = (m['description'] ?? '').toString();
        if (desc.isNotEmpty) m['artist'] = desc;
        items.add(toSheet(m, source));
      }
    }
    return items;
  }

  Future<List<PluginSearchResult>> getTopListDetail(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    // LX 音源：走 lx_toplist 兜底模块（_lxSource 由 getTopLists 写入 raw）
    final lxKey = item['_lxSource'];
    if (lxKey is String && lxKey.isNotEmpty) {
      final boardId = (item['id'] ?? '').toString();
      final songs = await lxToplistBoardSongsFallback(
        lxKey,
        boardId,
        page: page,
      );
      return songs.map((m) => lxSearchItemToResult(lxKey, m)).toList();
    }
    final list = await tryCallList(source, 'getTopListDetail', [item, page]);
    return maybeFillQqDurations(source, list);
  }

  Future<List<MfSheetItem>> enrichTopListCovers(
    PluginSource source,
    List<MfSheetItem> boards,
  ) async {
    if (boards.isEmpty || source.format == PluginFormat.lx) return boards;
    final counts = <String, int>{};
    for (final b in boards) {
      final c = b.coverUrl;
      if (c != null && c.isNotEmpty) counts[c] = (counts[c] ?? 0) + 1;
    }
    final generic = counts.entries
        .where((e) => e.value >= 3)
        .map((e) => e.key)
        .toSet();
    if (generic.isEmpty) return boards;

    final cache = await _loadTopListCoverCache();
    final now = DateTime.now().millisecondsSinceEpoch;
    final targets = <MfSheetItem>[];
    for (final b in boards) {
      if (targets.length >= topListCoverFetchCap) break;
      final c = b.coverUrl;
      if (c != null && generic.contains(c)) targets.add(b);
    }
    if (targets.isEmpty) return boards;

    final resolved = <MfSheetItem, String>{};
    Future<void> fetchOne(MfSheetItem b) async {
      final key = '${source.id}|${b.id}';
      final hit = cache[key];
      if (hit != null && now - jsonInt(hit['ts']) < pluginTopListCoverTtlMs) {
        final c = jsonNullableString(hit['cover']);
        if (c != null && c.isNotEmpty) resolved[b] = c;
        return;
      }
      final inflight = _topListCoverInflight[key];
      final task = inflight ?? _fetchTopListFirstCover(source, b.raw);
      _topListCoverInflight[key] = task;
      try {
        final cover = await task;
        if (cover != null && cover.isNotEmpty) {
          resolved[b] = cover;
          cache[key] = {'cover': cover, 'ts': now};
        }
      } catch (_) {
        // 拉取失败保持静态图标，不缓存失败结果
      } finally {
        if (identical(_topListCoverInflight[key], task)) {
          _topListCoverInflight.remove(key);
        }
      }
    }

    // 分批回填：避免一次性并发触发 B 站风控
    for (var i = 0; i < targets.length; i += 8) {
      await Future.wait(targets.skip(i).take(8).map(fetchOne));
    }
    if (resolved.isEmpty) return boards;
    await _saveTopListCoverCache(cache);
    return boards.map((b) {
      final cover = resolved[b];
      if (cover == null) return b;
      return MfSheetItem(
        id: b.id,
        title: b.title,
        artist: b.artist,
        coverUrl: cover,
        playCount: b.playCount,
        trackCount: b.trackCount,
        platform: b.platform,
        pluginId: b.pluginId,
        isTopList: b.isTopList,
        isAlbum: b.isAlbum,
        raw: b.raw,
      );
    }).toList();
  }

  Future<String?> _fetchTopListFirstCover(
    PluginSource source,
    Map<String, dynamic> item,
  ) async {
    final tracks = await getTopListDetail(source, item);
    for (final t in tracks) {
      final c = t.img;
      if (c != null && c.trim().isNotEmpty) return c;
    }
    return null;
  }

  // ==================== 推荐歌单 ====================

  Future<bool> supportsRecommendSheets(PluginSource source) async {
    if (source.format == PluginFormat.lx) {
      return lxToplistSources.contains(source);
    }
    return (await availableMethods(source)).contains('getRecommendSheetTags');
  }

  dynamic _defaultRecommendTag(dynamic tags) {
    if (tags is! Map) return null;
    final defaultTag = tags['defaultTag'];
    if (defaultTag != null) return defaultTag;
    final legacyTags = tags['tags'];
    if (legacyTags is List && legacyTags.isNotEmpty) return legacyTags.first;
    final data = jsonList(tags['data']);
    final firstData = data.isNotEmpty ? jsonMap(data.first) : null;
    final candidates = <Object?>[
      ...jsonList(tags['pinned']),
      ...jsonList(firstData?['data']),
    ];
    for (final candidate in candidates) {
      final m = jsonMap(candidate);
      if (m != null && m['id'] != null) return m;
    }
    return null;
  }

  Future<List<MfSheetItem>> getRecommendSheets(
    PluginSource source, {
    String? lxKey,
  }) async {
    if (source.format == PluginFormat.lx) {
      return _getLxRecommendSheets(source, lxKey: lxKey);
    }
    try {
      dynamic tag;
      try {
        tag = _defaultRecommendTag(
          await callPlugin(source, 'getRecommendSheetTags', []),
        );
      } catch (_) {
        // 标签接口异常不阻塞默认推荐，交由插件以 null 标签走自身默认逻辑
      }
      final result = await callPlugin(source, 'getRecommendSheetsByTag', [
        tag,
        1,
      ]);
      return extractMfResultList(result)
          .map((m) => toSheet(m, source))
          .where((s) => s.title.isNotEmpty)
          .toList();
    } catch (e) {
      sharedLogWarn('plugin', '[catalog] ${source.name} 推荐歌单获取失败: $e');
      return const [];
    }
  }

  Future<List<MfSheetItem>> _getLxRecommendSheets(
    PluginSource source, {
    String? lxKey,
  }) async {
    final keys = source.sources
        .where((k) => const {'wy', 'kg', 'kw', 'tx'}.contains(k))
        .where((k) => lxKey == null || k == lxKey)
        .toList();
    if (keys.isEmpty) return const [];
    try {
      final tags = await lxRecommendSheetTagsFallback(keys);
      Map<String, dynamic>? tag;
      final pinned = tags?['pinned'];
      if (pinned is List && pinned.isNotEmpty && pinned.first is Map) {
        final first = jsonMap(pinned.first) ?? const <String, dynamic>{};
        if (lxKey == null || (first['source'] ?? '').toString() == lxKey) {
          tag = first;
        }
      }
      final tagSource = (tag?['source'] ?? '').toString();
      final srcKey = tagSource.isNotEmpty ? tagSource : keys.first;
      var list = _lxRecommendSheetList(
        await lxRecommendSheetsByTagFallback(srcKey, tag, 1),
        srcKey,
        source,
      );
      if (list.isEmpty && tag != null) {
        list = _lxRecommendSheetList(
          await lxRecommendSheetsByTagFallback(keys.first, null, 1),
          keys.first,
          source,
        );
      }
      return list;
    } catch (e, st) {
      sharedLogWarn('plugin', '[catalog] ${source.name} LX推荐歌单获取失败: $e\n$st');
      return const [];
    }
  }

  List<MfSheetItem> _lxRecommendSheetList(
    Map<String, dynamic>? result,
    String fallbackSource,
    PluginSource source,
  ) {
    final data = result?['data'];
    if (data is! List) return const [];
    return jsonMapList(data)
        .map((m) {
          final src = (m['source'] ?? '').toString();
          m['_lxSource'] = src.isNotEmpty ? src : fallbackSource;
          m['_lxPlaylistId'] = (m['id'] ?? '').toString();
          return m;
        })
        .map((m) => toSheet(m, source))
        .where((s) => s.title.isNotEmpty)
        .toList();
  }

  // ==================== 歌单 ====================

  Future<({List<PluginSearchResult> songs, bool? isEnd})>
  getMusicSheetInfoWithEnd(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    final imported = _importedTracksOf(item);
    if (imported != null) {
      final songs = page == 1
          ? imported
                .map((e) => mfItemToSearchResult(e, source))
                .where((r) => r.name.isNotEmpty)
                .toList()
          : const <PluginSearchResult>[];
      return (songs: await maybeFillQqDurations(source, songs), isEnd: true);
    }
    final methods = await availableMethods(source);
    if (methods.contains('getMusicSheetInfo')) {
      final raw = await tryCallRaw(source, 'getMusicSheetInfo', [item, page]);
      if (raw != null) {
        final list = extractMfResultList(raw);
        if (list.isNotEmpty) {
          // 插件把 trackIds 放在 result.sheetItem 里回传，原样合并回 item
          final resultSheet = jsonMap(raw)?['sheetItem'];
          if (resultSheet is Map) {
            try {
              item.addAll(Map<String, dynamic>.from(resultSheet));
            } catch (_) {
              // 只读 map 忽略
            }
          }
          if (page == 1) {
            final fullSheet = await _hostFullSheetIfTruncated(
              source,
              item,
              list,
              extractMfIsEnd(raw),
            );
            if (fullSheet != null && fullSheet.isNotEmpty) {
              return (
                songs: await maybeFillQqDurations(source, fullSheet),
                isEnd: true,
              );
            }
          }
          final songs = list
              .map((e) => mfItemToSearchResult(e, source))
              .where((r) => r.name.isNotEmpty)
              .toList();
          return (
            songs: await maybeFillQqDurations(source, songs),
            isEnd: extractMfIsEnd(raw),
          );
        }
      }
    }
    if (page == 1 && methods.contains('search')) {
      final title = stripHtml(item['title'] ?? item['name'] ?? '');
      if (title.isNotEmpty) {
        final songs = await tryCallList(source, 'search', [title, 1, 'music']);
        return (songs: songs, isEnd: true);
      }
    }
    return (songs: const <PluginSearchResult>[], isEnd: true);
  }

  Future<List<PluginSearchResult>> getMusicSheetInfo(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    final r = await getMusicSheetInfoWithEnd(source, item, page: page);
    return r.songs;
  }

  // ==================== 宿主歌单全量兜底 ====================

  int? _sheetDeclaredCount(Map<String, dynamic> sheetItem) {
    const keys = [
      'trackCount',
      'trackcount',
      'track_count',
      'worksNum',
      'worksnum',
      'totalworks',
      'songcount',
      'songCount',
      'song_count',
      'totalSongNum',
      'total_song_num',
    ];
    final raw = sheetItem['rawData'];
    final rawMap = raw is Map ? Map<String, dynamic>.from(raw) : null;
    for (final entry in [sheetItem, ?rawMap]) {
      for (final k in keys) {
        final v = entry[k];
        final n = v is num
            ? v.toInt()
            : (v is String && RegExp(r'^\d+$').hasMatch(v)
                  ? int.tryParse(v)
                  : null);
        if (n != null && n > 0) return n;
      }
    }
    return null;
  }

  List<String> _sheetSongIdKeys(dynamic item) {
    if (item is! Map) return const [];
    final raw = item['rawData'];
    final rawMap = raw is Map ? Map<String, dynamic>.from(raw) : null;
    return [
          item['id'],
          item['songmid'],
          item['songId'],
          item['song_id'],
          item['hash'],
          item['audioId'],
          item['audio_id'],
          item['musicId'],
          if (rawMap != null) ...[
            rawMap['songmid'],
            rawMap['songId'],
            rawMap['hash'],
            rawMap['id'],
          ],
        ]
        .where((v) => v != null && v.toString().isNotEmpty)
        .map((v) => v.toString().toLowerCase())
        .toList();
  }

  Future<List<PluginSearchResult>?> _hostFullSheetIfTruncated(
    PluginSource source,
    Map<String, dynamic> sheetItem,
    List<Map<String, dynamic>> page1List,
    bool? page1IsEnd,
  ) async {
    final declared = _sheetDeclaredCount(sheetItem);
    if (declared != null && declared <= page1List.length) return null;
    if (page1IsEnd != true) return null;

    var probeCount = 0;
    var probeFirstKeys = const <String>[];
    try {
      final probeRaw = await tryCallRaw(source, 'getMusicSheetInfo', [
        sheetItem,
        2,
      ]);
      if (probeRaw != null) {
        final probeList = extractMfResultList(probeRaw);
        probeCount = probeList.length;
        probeFirstKeys = probeList.isNotEmpty
            ? _sheetSongIdKeys(probeList.first)
            : const [];
      }
    } catch (_) {
      // 第二页异常按「不翻页」处理
    }
    if (probeCount > 0) {
      final page1FirstKeys = _sheetSongIdKeys(page1List.first);
      final duplicated = probeFirstKeys.any(page1FirstKeys.contains);
      if (!duplicated) return null;
    }

    final rawId = jsonMap(sheetItem['rawData'])?['id'];
    final sheetId = (sheetItem['id'] ?? rawId ?? '').toString().trim();
    if (sheetId.isEmpty) return null;
    final page1Keys = <String>{
      for (final s in page1List) ..._sheetSongIdKeys(s),
    };

    final runners = <String, Future<HostSheetImportResult?> Function(String)>{
      'kg': KgSheetImport.import,
      'wy': WySheetImport.import,
      'tx': TxSheetImport.import,
      'kw': KwSheetImport.import,
      'mg': MgSheetImport.import,
    };
    for (final entry in runners.entries) {
      try {
        final result = await entry.value(sheetId);
        if (result == null ||
            result.tracks.isEmpty ||
            result.tracks.length <= page1List.length) {
          continue;
        }
        final overlapped = result.tracks.any(
          (s) => _sheetSongIdKeys(s).any(page1Keys.contains),
        );
        if (!overlapped) continue;
        sharedLogDebug(
          'plugin',
          '[${source.name}] 歌单详情单页截断(${page1List.length}/'
              '${result.tracks.length})，宿主 ${entry.key} 全量兜底: $sheetId',
        );
        return result.tracks
            .map((e) => mfItemToSearchResult(e, source))
            .where((r) => r.name.isNotEmpty)
            .toList();
      } catch (e) {
        sharedLogWarn('plugin', '[${source.name}] 宿主 ${entry.key} 歌单详情兜底失败: $e');
      }
    }
    return null;
  }

  List<Map<String, dynamic>>? _importedTracksOf(Map<String, dynamic> item) {
    final raw = item['_importedTracks'];
    if (raw is List && raw.isNotEmpty) {
      return jsonMapList(raw);
    }
    return null;
  }

  Future<bool> supportsSheetImport(PluginSource source) =>
      availableMethods(source).then(
        (m) => m.contains('importMusicSheet') || m.contains('importPlaylist'),
      );

  Future<List<Map<String, dynamic>>> importSheetRaw(
    PluginSource source,
    String urlLike,
  ) async {
    final methods = await availableMethods(source);
    if (!methods.contains('importMusicSheet')) return const [];
    return tryCallRawList(source, 'importMusicSheet', [urlLike]);
  }

  Future<List<PluginSearchResult>> importMusicSheet(
    PluginSource source,
    String urlLike,
  ) async {
    final raw = await importSheetRaw(source, urlLike);
    if (raw.isEmpty) return const [];
    final songs = raw
        .map((e) => mfItemToSearchResult(e, source))
        .where((r) => r.name.isNotEmpty)
        .take(2000)
        .toList();
    return maybeFillQqDurations(source, songs);
  }

  Future<PluginSearchResult?> importMusicItem(
    PluginSource source,
    String urlLike,
  ) async {
    final methods = await availableMethods(source);
    if (!methods.contains('importMusicItem')) return null;
    final raw = await tryCallRaw(source, 'importMusicItem', [urlLike]);
    if (raw == null) return null;
    Map<String, dynamic>? item;
    final rawMap = jsonMap(raw);
    if (rawMap != null &&
        (rawMap['id'] != null || rawMap['songmid'] != null)) {
      item = rawMap;
    } else {
      final list = extractMfResultList(raw);
      if (list.isNotEmpty) item = list.first;
    }
    if (item == null) return null;
    final r = mfItemToSearchResult(item, source);
    return r.name.isEmpty ? null : r;
  }

  /// 链接/歌单 ID 精确导入：am importPlaylist → 插件 importMusicSheet →
  /// 宿主兜底。返回 null 表示该音源无法精确导入此输入。
  Future<MfSheetItem?> importSheetExact(
    PluginSource source,
    String keyword,
  ) async {
    final methods = await availableMethods(source);
    if (methods.contains('importPlaylist')) {
      final raw = await tryCallRaw(source, 'importPlaylist', [keyword]);
      final sheet = _sheetFromAnimeImport(source, keyword, raw);
      if (sheet != null) return sheet;
    }
    final importKeyword = await pluginNormalizeSheetLinkKeyword(keyword);
    if (pluginQqShareLinkMissingId(keyword)) {
      final txSheet = await txFallbackSheet(source, keyword);
      if (txSheet != null) return txSheet;
      return null;
    }
    final directRaw = await tryCallRaw(source, 'importMusicSheet', [
      importKeyword,
    ]);
    final directTracks = <Map<String, dynamic>>[];
    var directTitle = '';
    final rawMap = jsonMap(directRaw);
    if (directRaw is List) {
      directTracks.addAll(extractMfResultList(directRaw));
    } else if (rawMap != null) {
      directTitle = rawMap['title']?.toString() ?? '';
      final ml = rawMap['musicList'];
      if (ml is List) directTracks.addAll(extractMfResultList(ml));
    }
    if (directTracks.isNotEmpty) {
      final sheet = sheetFromImportedTracks(
        source,
        importKeyword,
        directTracks,
      ).first;
      if (directTitle.trim().isEmpty) return sheet;
      return MfSheetItem(
        id: sheet.id,
        title: directTitle,
        coverUrl: sheet.coverUrl,
        trackCount: sheet.trackCount,
        artist: sheet.artist,
        platform: sheet.platform,
        pluginId: sheet.pluginId,
        raw: sheet.raw,
      );
    }
    for (final fallback in [
      kgFallbackSheet,
      qsFallbackSheet,
      wyFallbackSheet,
      txFallbackSheet,
      kwFallbackSheet,
      mgFallbackSheet,
    ]) {
      final sheet = await fallback(source, keyword);
      if (sheet != null) return sheet;
    }
    return null;
  }

  Future<List<MfSheetItem>> searchSheets(
    PluginSource source,
    String keyword,
  ) async {
    final linkLike = await pluginLooksLikeSheetLinkOrId(keyword);
    if (linkLike) {
      final exact = await importSheetExact(source, keyword);
      if (exact != null) return [exact];
    }
    for (final type in ['sheet', 'playlist', 'album']) {
      final list = await tryCallRawList(source, 'search', [keyword, 1, type]);
      if (list.isEmpty) continue;
      final sheets = list
          .map((m) {
            if (type == 'album') m['_isAlbum'] = true;
            return toSheet(m, source);
          })
          .where((s) => s.title.isNotEmpty)
          .toList();
      if (sheets.isNotEmpty) return sheets;
    }
    if (!linkLike) {
      final rawTracks = await tryCallRawList(source, 'importMusicSheet', [
        keyword,
      ]);
      if (rawTracks.isNotEmpty) {
        return sheetFromImportedTracks(source, keyword, rawTracks);
      }
    }
    return const [];
  }

  List<MfSheetItem> sheetFromImportedTracks(
    PluginSource source,
    String keyword,
    List<Map<String, dynamic>> tracks,
  ) {
    final title = sharedTr('{name}收藏夹', {'name': source.name});
    return [
      MfSheetItem(
        id: keyword,
        title: title,
        coverUrl: extractCover(tracks.first),
        trackCount: tracks.length,
        platform: source.name,
        pluginId: source.id,
        raw: {'id': keyword, 'title': title, '_importedTracks': tracks},
      ),
    ];
  }

  Future<MfSheetItem> hostImportSheetItem(
    PluginSource source,
    String keyword,
    HostSheetImportResult result,
  ) async {
    final songs = result.tracks
        .map((e) => mfItemToSearchResult(e, source))
        .where((r) => r.name.isNotEmpty)
        .toList();
    final title = result.name.isNotEmpty
        ? result.name
        : sharedTr('{name}收藏夹', {'name': source.name});
    return MfSheetItem(
      id: keyword,
      title: title,
      artist: result.author,
      coverUrl: result.cover.isNotEmpty
          ? result.cover
          : (result.tracks.isNotEmpty
                ? extractCover(result.tracks.first)
                : null),
      trackCount: songs.isNotEmpty ? songs.length : result.tracks.length,
      platform: source.name,
      pluginId: source.id,
      raw: {'id': keyword, 'title': title, '_importedTracks': result.tracks},
    );
  }

  // ==================== 平台宿主兜底歌单 ====================

  Future<MfSheetItem?> kgFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        KgSheetImport.isKgKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            KgSheetImport.isKgSource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('kg')) return null;
    final kg = await KgSheetImport.import(keyword);
    if (kg == null || kg.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, kg);
  }

  Future<MfSheetItem?> qsFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        QishuiSheetImport.isQishuiKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            QishuiSheetImport.isQishuiSource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('qishui')) return null;
    final qs = await QishuiSheetImport.import(keyword);
    if (qs == null || qs.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, qs);
  }

  Future<MfSheetItem?> wyFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        WySheetImport.isWyKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            WySheetImport.isWySource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('wy')) return null;
    final wy = await WySheetImport.import(keyword);
    if (wy == null || wy.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, wy);
  }

  Future<MfSheetItem?> txFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        TxSheetImport.isTxKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            TxSheetImport.isTxSource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('tx')) return null;
    final tx = await TxSheetImport.import(keyword);
    if (tx == null || tx.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, tx);
  }

  Future<MfSheetItem?> kwFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        KwSheetImport.isKwKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            KwSheetImport.isKwSource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('kw')) return null;
    final kw = await KwSheetImport.import(keyword);
    if (kw == null || kw.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, kw);
  }

  Future<MfSheetItem?> mgFallbackSheet(
    PluginSource source,
    String keyword,
  ) async {
    final applicable =
        MgSheetImport.isMgKeyword(keyword) ||
        (await pluginLooksLikeSheetLinkOrId(keyword) &&
            MgSheetImport.isMgSource(source.name, source.sources));
    if (!applicable || !_hasEnabledPlatform('mg')) return null;
    final mg = await MgSheetImport.import(keyword);
    if (mg == null || mg.tracks.isEmpty) return null;
    return hostImportSheetItem(source, keyword, mg);
  }

  /// 宿主侧歌单兜底导入（歌单源更新链路用）：返回原始曲目 map。
  Future<List<Map<String, dynamic>>> importHostSheetRaw(
    PluginSource source,
    String urlLike,
  ) async {
    Future<bool> _nonEmptyTracks(HostSheetImportResult? result) async {
      if (result == null || result.tracks.isEmpty) return false;
      final songs = result.tracks
          .map((e) => mfItemToSearchResult(e, source))
          .where((r) => r.name.isNotEmpty)
          .toList();
      return songs.isNotEmpty;
    }

    final kg = _hasEnabledPlatform('kg')
        ? await KgSheetImport.import(urlLike)
        : null;
    if (await _nonEmptyTracks(kg)) return kg!.tracks;
    final qs = _hasEnabledPlatform('qishui')
        ? await QishuiSheetImport.import(urlLike)
        : null;
    if (await _nonEmptyTracks(qs)) return qs!.tracks;
    if ((WySheetImport.isWyKeyword(urlLike) ||
            WySheetImport.isWySource(source.name, source.sources)) &&
        _hasEnabledPlatform('wy')) {
      final wy = await WySheetImport.import(urlLike);
      if (await _nonEmptyTracks(wy)) return wy!.tracks;
    }
    if ((TxSheetImport.isTxKeyword(urlLike) ||
            TxSheetImport.isTxSource(source.name, source.sources)) &&
        _hasEnabledPlatform('tx')) {
      final tx = await TxSheetImport.import(urlLike);
      if (await _nonEmptyTracks(tx)) return tx!.tracks;
    }
    if ((KwSheetImport.isKwKeyword(urlLike) ||
            KwSheetImport.isKwSource(source.name, source.sources)) &&
        _hasEnabledPlatform('kw')) {
      final kw = await KwSheetImport.import(urlLike);
      if (await _nonEmptyTracks(kw)) return kw!.tracks;
    }
    if ((MgSheetImport.isMgKeyword(urlLike) ||
            MgSheetImport.isMgSource(source.name, source.sources)) &&
        _hasEnabledPlatform('mg')) {
      final mg = await MgSheetImport.import(urlLike);
      if (await _nonEmptyTracks(mg)) return mg!.tracks;
    }
    return const [];
  }

  MfSheetItem? _sheetFromAnimeImport(
    PluginSource source,
    String keyword,
    Object? raw,
  ) {
    final rawMap = jsonMap(raw);
    if (rawMap == null) return null;
    final list = rawMap['list'];
    if (list is! List || list.isEmpty) return null;
    final tracks = jsonMapList(list);
    final title = (rawMap['title'] ?? '').toString().trim();
    final total = toInt(rawMap['total']) ?? 0;
    return MfSheetItem(
      id: keyword,
      title: title.isNotEmpty
          ? title
          : sharedTr('{name}歌单', {'name': source.name}),
      artist: (rawMap['creator'] ?? '').toString(),
      coverUrl: (rawMap['cover'] ?? '').toString(),
      trackCount: total > 0 ? total : tracks.length,
      platform: source.name,
      pluginId: source.id,
      raw: {'id': keyword, 'title': title, '_importedTracks': tracks},
    );
  }

  // ==================== 歌手 ====================

  Future<List<MfArtistItem>> searchArtists(
    PluginSource source,
    String keyword,
  ) async {
    final list = await tryCallRawList(source, 'search', [keyword, 1, 'artist']);
    return list
        .map((m) => toArtist(m, source))
        .where((a) => a.name.isNotEmpty)
        .toList();
  }

  Future<List<PluginSearchResult>> getArtistWorks(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    final methods = await availableMethods(source);
    if (methods.contains('getArtistWorks')) {
      final list = await tryCallList(source, 'getArtistWorks', [
        item,
        page,
        'music',
      ]);
      if (list.isNotEmpty) return maybeFillQqDurations(source, list);
    }
    if (page == 1 && methods.contains('search')) {
      final name = stripHtml(
        item['name'] ?? item['title'] ?? item['artist'] ?? '',
      );
      if (name.isNotEmpty) {
        return tryCallList(source, 'search', [name, 1, 'music']);
      }
    }
    return const [];
  }

  Future<List<MfAlbumItem>> getArtistAlbums(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    final list = await tryCallRawList(source, 'getArtistWorks', [
      item,
      page,
      'album',
    ]);
    return list
        .map((m) => toAlbum(m, source))
        .where((a) => a.name.isNotEmpty)
        .toList();
  }

  Future<String> getArtistInfo(
    PluginSource source,
    Map<String, dynamic> item,
  ) async {
    try {
      final methods = await availableMethods(source);
      if (!methods.contains('getArtistInfo')) return '';
      final info = await callPlugin(source, 'getArtistInfo', [item]);
      final infoMap = jsonMap(info);
      if (infoMap == null) return '';
      return extractDescription(infoMap);
    } catch (e) {
      sharedLogDebug('plugin', '[artist] ${source.name} 获取歌手简介失败: $e');
      return '';
    }
  }

  // ==================== 专辑 ====================

  Future<List<MfAlbumItem>> searchAlbums(
    PluginSource source,
    String keyword,
  ) async {
    final list = await tryCallRawList(source, 'search', [keyword, 1, 'album']);
    var albums = list.map((m) => toAlbum(m, source)).toList();
    if (albums.isEmpty && isQqMusicPluginSource(source, platformOf(source))) {
      final fb = await qqHostAlbumSearchFallback(source, keyword);
      albums = fb.map((m) => toAlbum(m, source)).toList();
    }
    return albums.where((a) => a.name.isNotEmpty).toList();
  }

  Future<({List<PluginSearchResult> songs, bool? isEnd})> getAlbumSongsWithEnd(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) async {
    final methods = await availableMethods(source);
    if (!methods.contains('getAlbumInfo')) {
      if (methods.contains('search')) {
        final title = stripHtml(
          item['title'] ?? item['name'] ?? item['album'] ?? '',
        );
        if (title.isNotEmpty) {
          final songs = await tryCallList(source, 'search', [
            title,
            1,
            'music',
          ]);
          return (songs: songs, isEnd: true);
        }
      }
      return (songs: const <PluginSearchResult>[], isEnd: true);
    }
    final req = Map<String, dynamic>.from(item);
    final albumMid = req['albumMID'] ?? req['albummid'] ?? req['albumMid'];
    if (albumMid != null && req['albumMID'] == null) {
      req['albumMID'] = albumMid;
    }
    final raw = await tryCallRaw(source, 'getAlbumInfo', [req, page]);
    var songs = const <PluginSearchResult>[];
    bool? isEnd;
    if (raw != null) {
      final rawList = extractMfResultList(raw);
      if (rawList.isNotEmpty) {
        songs = rawList
            .map((e) => mfItemToSearchResult(e, source))
            .where((r) => r.name.isNotEmpty)
            .toList();
        isEnd = extractMfIsEnd(raw);
      }
    }
    if (songs.isEmpty && isQqMusicPluginSource(source, platformOf(source))) {
      final mid = (albumMid ?? '').toString();
      if (mid.isNotEmpty) {
        songs = await qqHostAlbumSongsFallback(source, mid, page: page);
        isEnd = songs.length < 30;
      }
    }
    return (
      songs: await maybeFillQqDurations(source, songs),
      isEnd: isEnd,
    );
  }

  // ==================== 单曲搜索（MusicFree） ====================

  String? platformOf(PluginSource source) {
    final meta = engine.metadataOf(source.id);
    final p = meta?['platform'];
    return p is String && p.isNotEmpty ? p : null;
  }

  Future<List<PluginSearchResult>> maybeFillQqDurations(
    PluginSource source,
    List<PluginSearchResult> list,
  ) async => qqFillSongDurations(source, platformOf(source), list);

  Future<List<PluginSearchResult>> searchMusic(
    PluginSource source,
    String keyword, {
    int limit = 30,
  }) async {
    // MusicFree 插件 search(keyword, page) 单页约 30 条且无翻页入口：
    // 按页序并行拉取（初始 3 页；上限 10 页）拼取去重。
    final pageCount = ((limit / 30).ceil()).clamp(1, 10);
    final pages = await Future.wait([
      for (var p = 1; p <= pageCount; p++)
        tryCallList(source, 'search', [keyword, p, 'music'], limit: limit),
    ]);
    final seen = <String>{};
    final results = <PluginSearchResult>[];
    for (final page in pages) {
      for (final r in page) {
        final key = r.songmid.isNotEmpty
            ? '${r.source}:${r.songmid}'
            : '${r.source}:${r.name}:${r.singer}';
        if (seen.add(key)) results.add(r);
      }
    }
    if (results.isNotEmpty) return results;
    if (isQqMusicPluginSource(source, platformOf(source))) {
      return qqHostSearchFallback(source, keyword, limit: limit);
    }
    return results;
  }
}

/// 插件目录服务公共委托层：暴露两端共用的完整调用面。
/// 各端 `PluginCatalogService` 继承本类，仅保留引擎适配构造、端专属静态
/// 规则与队列项转换（QueueItem 模型不同）。
class PluginCatalogServiceCore {
  PluginCatalogServiceCore({
    required PluginCatalogEngineAdapter adapter,
    required List<PluginSource> sources,
    int topListCoverFetchCap = 12,
  }) : catalog = PluginCatalogCore(
         engine: adapter,
         sources: sources,
         topListCoverFetchCap: topListCoverFetchCap,
       );

  final PluginCatalogCore catalog;

  List<PluginSource> get musicFreeSources => catalog.musicFreeSources;
  List<PluginSource> get lxToplistSources => catalog.lxToplistSources;

  Future<Set<String>> availableMethods(PluginSource source) =>
      catalog.availableMethods(source);

  Future<bool> supportsTopLists(PluginSource source) =>
      catalog.supportsTopLists(source);

  Future<dynamic> callPlugin(
    PluginSource source,
    String method,
    List<dynamic> args, {
    int timeoutMs = 30000,
  }) => catalog.callPlugin(source, method, args, timeoutMs: timeoutMs);

  Future<List<MfSheetItem>> getTopLists(
    PluginSource source, {
    String? lxKey,
  }) => catalog.getTopLists(source, lxKey: lxKey);

  Future<List<PluginSearchResult>> getTopListDetail(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getTopListDetail(source, item, page: page);

  Future<List<MfSheetItem>> enrichTopListCovers(
    PluginSource source,
    List<MfSheetItem> boards,
  ) => catalog.enrichTopListCovers(source, boards);

  Future<bool> supportsRecommendSheets(PluginSource source) =>
      catalog.supportsRecommendSheets(source);

  Future<List<MfSheetItem>> getRecommendSheets(
    PluginSource source, {
    String? lxKey,
  }) => catalog.getRecommendSheets(source, lxKey: lxKey);

  Future<({List<PluginSearchResult> songs, bool? isEnd})>
  getMusicSheetInfoWithEnd(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getMusicSheetInfoWithEnd(source, item, page: page);

  Future<List<PluginSearchResult>> getMusicSheetInfo(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getMusicSheetInfo(source, item, page: page);

  Future<bool> supportsSheetImport(PluginSource source) =>
      catalog.supportsSheetImport(source);

  Future<List<Map<String, dynamic>>> importSheetRaw(
    PluginSource source,
    String urlLike,
  ) => catalog.importSheetRaw(source, urlLike);

  Future<List<PluginSearchResult>> importMusicSheet(
    PluginSource source,
    String urlLike,
  ) => catalog.importMusicSheet(source, urlLike);

  Future<PluginSearchResult?> importMusicItem(
    PluginSource source,
    String urlLike,
  ) => catalog.importMusicItem(source, urlLike);

  Future<MfSheetItem?> importSheetExact(
    PluginSource source,
    String keyword,
  ) => catalog.importSheetExact(source, keyword);

  Future<List<MfSheetItem>> searchSheets(
    PluginSource source,
    String keyword,
  ) => catalog.searchSheets(source, keyword);

  List<MfSheetItem> sheetFromImportedTracks(
    PluginSource source,
    String keyword,
    List<Map<String, dynamic>> tracks,
  ) => catalog.sheetFromImportedTracks(source, keyword, tracks);

  Future<MfSheetItem> hostImportSheetItem(
    PluginSource source,
    String keyword,
    HostSheetImportResult result,
  ) => catalog.hostImportSheetItem(source, keyword, result);

  Future<MfSheetItem?> kgFallbackSheet(PluginSource source, String keyword) =>
      catalog.kgFallbackSheet(source, keyword);

  Future<MfSheetItem?> qsFallbackSheet(PluginSource source, String keyword) =>
      catalog.qsFallbackSheet(source, keyword);

  Future<MfSheetItem?> wyFallbackSheet(PluginSource source, String keyword) =>
      catalog.wyFallbackSheet(source, keyword);

  Future<MfSheetItem?> txFallbackSheet(PluginSource source, String keyword) =>
      catalog.txFallbackSheet(source, keyword);

  Future<MfSheetItem?> kwFallbackSheet(PluginSource source, String keyword) =>
      catalog.kwFallbackSheet(source, keyword);

  Future<MfSheetItem?> mgFallbackSheet(PluginSource source, String keyword) =>
      catalog.mgFallbackSheet(source, keyword);

  Future<List<Map<String, dynamic>>> importHostSheetRaw(
    PluginSource source,
    String urlLike,
  ) => catalog.importHostSheetRaw(source, urlLike);

  Future<List<MfArtistItem>> searchArtists(
    PluginSource source,
    String keyword,
  ) => catalog.searchArtists(source, keyword);

  Future<List<PluginSearchResult>> getArtistWorks(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getArtistWorks(source, item, page: page);

  Future<List<MfAlbumItem>> getArtistAlbums(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getArtistAlbums(source, item, page: page);

  Future<String> getArtistInfo(
    PluginSource source,
    Map<String, dynamic> item,
  ) => catalog.getArtistInfo(source, item);

  Future<List<MfAlbumItem>> searchAlbums(
    PluginSource source,
    String keyword,
  ) => catalog.searchAlbums(source, keyword);

  Future<({List<PluginSearchResult> songs, bool? isEnd})>
  getAlbumSongsWithEnd(
    PluginSource source,
    Map<String, dynamic> item, {
    int page = 1,
  }) => catalog.getAlbumSongsWithEnd(source, item, page: page);

  Future<List<PluginSearchResult>> maybeFillQqDurations(
    PluginSource source,
    List<PluginSearchResult> list,
  ) => catalog.maybeFillQqDurations(source, list);

  Future<List<PluginSearchResult>> searchMusic(
    PluginSource source,
    String keyword, {
    int limit = 30,
  }) => catalog.searchMusic(source, keyword, limit: limit);

  Future<List<PluginSearchResult>> tryCallList(
    PluginSource source,
    String method,
    List<dynamic> args, {
    int limit = 100,
  }) => catalog.tryCallList(source, method, args, limit: limit);

  Future<dynamic> tryCallRaw(
    PluginSource source,
    String method,
    List<dynamic> args,
  ) => catalog.tryCallRaw(source, method, args);

  Future<List<Map<String, dynamic>>> tryCallRawList(
    PluginSource source,
    String method,
    List<dynamic> args,
  ) => catalog.tryCallRawList(source, method, args);

  MfSheetItem toSheet(
    Map<String, dynamic> m,
    PluginSource source, {
    dynamic categoryTitle,
  }) => catalog.toSheet(m, source, categoryTitle: categoryTitle);
}
