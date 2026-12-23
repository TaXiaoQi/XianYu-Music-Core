import 'dart:convert';

import 'package:crypto/crypto.dart';

import 'client_hooks.dart';
import 'json_safe.dart';
import 'plugin_models.dart';

// ==================== MusicFree 协议条目模型 ====================

class MfSheetItem {
  final String id;
  final String title;
  final String artist;
  final String? coverUrl;
  final int? playCount;
  final int? trackCount;
  final String platform;
  final String pluginId;
  final bool isTopList;
  final bool isAlbum;
  final Map<String, dynamic> raw;

  const MfSheetItem({
    required this.id,
    required this.title,
    this.artist = '',
    this.coverUrl,
    this.playCount,
    this.trackCount,
    this.platform = '',
    required this.pluginId,
    this.isTopList = false,
    this.isAlbum = false,
    required this.raw,
  });

  String get subtitle {
    final tc = trackCount;
    final pc = playCount;
    final parts = <String>[
      if (artist.isNotEmpty) artist,
      if (tc != null && tc > 0) sharedTr('{n} 首', {'n': tc}),
      if (pc != null && pc > 0) _formatCount(pc),
    ];
    return parts.join(' · ');
  }

  static String _formatCount(int n) {
    if (n >= 100000000) {
      return sharedTr('{n}亿', {'n': (n / 100000000).toStringAsFixed(1)});
    }
    if (n >= 10000) {
      return sharedTr('{n}万', {'n': (n / 10000).toStringAsFixed(1)});
    }
    return '$n';
  }
}

class MfArtistItem {
  final String id;
  final String name;
  final String? avatarUrl;
  final String platform;
  final String pluginId;
  final Map<String, dynamic> raw;

  const MfArtistItem({
    required this.id,
    required this.name,
    this.avatarUrl,
    this.platform = '',
    required this.pluginId,
    required this.raw,
  });
}

class MfAlbumItem {
  final String id;
  final String name;
  final String artist;
  final String? coverUrl;
  final String platform;
  final String pluginId;
  final Map<String, dynamic> raw;

  const MfAlbumItem({
    required this.id,
    required this.name,
    this.artist = '',
    this.coverUrl,
    this.platform = '',
    required this.pluginId,
    required this.raw,
  });
}

// ==================== 平台 Core 能力注入 ====================

typedef PluginCatalogEncryptNeteaseFn = String Function(String picId);
typedef PluginCatalogNormalizeKuwoFn = String? Function(String url);
typedef PluginCatalogBuildKuwoAlbumFn =
    String? Function({required String webAlbumpicShort, required int size});
typedef PluginCatalogLxCoverFetchFn =
    Future<String> Function(String songInfoJson);

/// 各端在启动时注入 Core 优先调用；未注入时全部走 Dart fallback。
class PluginCatalogCoreHooks {
  const PluginCatalogCoreHooks({
    this.encryptNeteasePicId,
    this.normalizeKuwoCoverUrl,
    this.buildKuwoAlbumCoverUrl,
    this.getLxCover,
    this.looksLikeSheetLinkOrId,
    this.normalizeSheetLinkKeyword,
    this.qqShareLinkMissingId,
  });

  final PluginCatalogEncryptNeteaseFn? encryptNeteasePicId;
  final PluginCatalogNormalizeKuwoFn? normalizeKuwoCoverUrl;
  final PluginCatalogBuildKuwoAlbumFn? buildKuwoAlbumCoverUrl;
  final PluginCatalogLxCoverFetchFn? getLxCover;
  final Future<bool> Function(String keyword)? looksLikeSheetLinkOrId;
  final Future<String?> Function(String keyword)? normalizeSheetLinkKeyword;
  final bool Function(String keyword)? qqShareLinkMissingId;
}

PluginCatalogCoreHooks pluginCatalogCoreHooks = const PluginCatalogCoreHooks();

void configurePluginCatalogCoreHooks(PluginCatalogCoreHooks hooks) {
  pluginCatalogCoreHooks = hooks;
}

// ==================== 歌单链接 / ID 规则（Core 优先 + fallback） ====================

/// Dart 同步实现（与 Core 行为对齐，含酷狗 gcid/global_collection_id）。
bool looksLikeSheetLinkOrIdFallback(String keyword) {
  final t = keyword.trim().toLowerCase();
  if (t.isEmpty) return false;
  if (RegExp(r'^\d{6,}$').hasMatch(t)) return true;
  return RegExp(
    r'https?://|\.com|\.cn|\.cc|netease|kugou|kuwo|qishui|douyin|qq\.com|gcid_|global_collection_id',
  ).hasMatch(t);
}

Future<bool> pluginLooksLikeSheetLinkOrId(String keyword) async {
  final hook = pluginCatalogCoreHooks.looksLikeSheetLinkOrId;
  if (hook != null) {
    try {
      return await hook(keyword);
    } catch (e) {
      sharedLogDebug('plugin', 'Core looksLikeSheetLinkOrId 失败，回退 Dart: $e');
    }
  }
  return looksLikeSheetLinkOrIdFallback(keyword);
}

String? _extractFirstCatalogUrl(String text) {
  final m = RegExp(r'https?://[^\s<>"{}|\\^`\[\]]+').firstMatch(text);
  return m?.group(0);
}

String? _matchSheetPatterns(String text) {
  // 酷狗 gcid：命中 → 整串透传（保留 gcid_ 前缀），位于路径正则之前
  if (RegExp(r'gcid_(\w+)').hasMatch(text)) return text;
  final patterns = <RegExp>[
    RegExp(r'/playlist/(\d+)'),
    RegExp(r'/playlist/(\d+)/\d+/.+'),
    RegExp(r'[?&]id=(\d+)'),
    RegExp(r'playlistId=(\d+)'),
    RegExp(r'playlists?_detail/(\d+)'),
    RegExp(r'/playsquare/(\d+)'),
    RegExp(r'/(\d+)\.html'),
    RegExp(r'/special/(?:single/)?(\d+)'),
  ];
  for (final re in patterns) {
    final m = re.firstMatch(text);
    if (m != null) return m.group(1)!;
  }
  if (text.contains('global_collection_id')) return text;
  return null;
}

String normalizeSheetLinkKeywordFallback(String keyword) {
  final t = keyword.trim();
  if (RegExp(r'^\d+$').hasMatch(t)) return t;
  if (!looksLikeSheetLinkOrIdFallback(t)) return t;
  final candidates = <String>[t];
  final extracted = _extractFirstCatalogUrl(t);
  if (extracted != null && extracted != t) candidates.add(extracted);
  for (final cand in candidates) {
    final hit = _matchSheetPatterns(cand);
    if (hit != null) return hit;
  }
  return t;
}

Future<String> pluginNormalizeSheetLinkKeyword(String keyword) async {
  final hook = pluginCatalogCoreHooks.normalizeSheetLinkKeyword;
  if (hook != null) {
    try {
      final n = await hook(keyword);
      if (n != null) return n;
      return keyword.trim();
    } catch (e) {
      sharedLogDebug('plugin', 'Core normalizeSheetLinkKeyword 失败，回退 Dart: $e');
    }
  }
  return normalizeSheetLinkKeywordFallback(keyword);
}

/// 判断输入是否为「缺歌单 id 的 QQ 分享页链接」。
bool qqShareLinkMissingIdFallback(String keyword) {
  final t = keyword.trim().toLowerCase();
  if (!t.contains('y.qq.com')) return false;
  if (!t.contains('playlist.html') && !t.contains('taoge.html')) {
    return false;
  }
  return !RegExp(
    r'[?&]id=\d+|/playlist/\d+|/playsquare/\d+|"?(disstid|dissid)"?\s*:',
  ).hasMatch(t);
}

bool pluginQqShareLinkMissingId(String keyword) {
  final hook = pluginCatalogCoreHooks.qqShareLinkMissingId;
  if (hook != null) {
    try {
      return hook(keyword);
    } catch (e) {
      sharedLogDebug('plugin', 'Core qqShareLinkMissingId 失败，回退 Dart: $e');
    }
  }
  return qqShareLinkMissingIdFallback(keyword);
}

// ==================== 通用解析工具（顶层函数，供页面复用） ====================

String stripHtml(Object? v) {
  if (v is! String) return '';
  return v.replaceAll(RegExp(r'<[^>]*>'), '').trim();
}

int? toInt(Object? v) {
  if (v is num) return v.toInt();
  if (v is String) return int.tryParse(v);
  return null;
}

bool? extractMfIsEnd(Object? result) {
  if (result is! Map) return null;
  final isEnd = result['isEnd'];
  if (isEnd is bool) return isEnd;
  final isEndSnake = result['is_end'];
  if (isEndSnake is bool) return isEndSnake;
  for (final v in result.values) {
    if (v is Map) {
      final inner = v['isEnd'];
      if (inner is bool) return inner;
      final innerSnake = v['is_end'];
      if (innerSnake is bool) return innerSnake;
    }
  }
  return null;
}

List<Map<String, dynamic>> extractMfResultList(Object? result) {
  if (result is List) return jsonMapList(result);
  if (result is! Map) return const [];
  const fields = [
    'musicList',
    'musiclist',
    'songList',
    'songlist',
    'song_list',
    'songs',
    'tracks',
    'dataList',
    'list',
    'items',
    'data',
    'resData',
    'sheetList',
    'sheetlist',
    'playlists',
    'playlist',
  ];
  for (final f in fields) {
    final v = result[f];
    if (v is List && v.isNotEmpty) return jsonMapList(v);
  }
  for (final f in fields) {
    final v = result[f];
    if (v is Map) {
      final inner = extractMfResultList(v);
      if (inner.isNotEmpty) return inner;
    }
  }
  return const [];
}

String extractArtistText(Map<String, dynamic> item) {
  final artist = item['artist'];
  if (artist is String) return stripHtml(artist);
  final singer = item['singer'];
  if (singer is String) return stripHtml(singer);
  for (final key in ['artists', 'ar']) {
    final v = item[key];
    if (v is List) {
      return v
          .map((a) => a is String ? a : (a is Map ? (a['name'] ?? '') : ''))
          .where((s) => s.toString().isNotEmpty)
          .join('/');
    }
  }
  return '';
}

String extractAlbumText(Map<String, dynamic> item) {
  final album = item['album'];
  if (album is String) return stripHtml(album);
  if (album is Map && album['name'] is String) {
    return stripHtml(album['name']);
  }
  for (final key in ['albumName', 'al']) {
    final v = item[key];
    if (v is String) return stripHtml(v);
    if (v is Map && v['name'] is String) return stripHtml(v['name']);
  }
  return '';
}

String? extractAlbumId(Map<String, dynamic> item) {
  for (final key in ['albumId', 'album_id', 'al', 'album']) {
    final v = item[key];
    if (v is String) {
      final t = v.trim();
      if (t.isNotEmpty) return t;
    } else if (v is num && v != 0) {
      return v.toInt().toString();
    } else if (v is Map) {
      final id = v['id'];
      if (id is String && id.trim().isNotEmpty) return id.trim();
      if (id is num && id != 0) return id.toInt().toString();
    }
  }
  return null;
}

String encryptNeteasePicIdFallback(String id) {
  const magic = '3go8&\$8*3*3h0k(2)2';
  final m = magic.codeUnits;
  final xored = List<int>.generate(
    id.length,
    (i) => id.codeUnitAt(i) ^ m[i % m.length],
  );
  final digest = md5.convert(xored);
  return base64.encode(digest.bytes).replaceAll('/', '_').replaceAll('+', '-');
}

String _encryptNeteasePicId(String id) {
  final hook = pluginCatalogCoreHooks.encryptNeteasePicId;
  if (hook != null) {
    try {
      return hook(id);
    } catch (e) {
      sharedLogDebug('plugin', 'Core encryptNeteasePicId 失败，回退 Dart: $e');
    }
  }
  return encryptNeteasePicIdFallback(id);
}

String? _neteaseCoverUrlFromPicId(Object? picId) {
  String? id;
  if (picId is String) {
    final t = picId.trim();
    if (t.isNotEmpty && t != '0' && RegExp(r'^\d+$').hasMatch(t)) id = t;
  } else if (picId is int && picId != 0 && picId < 9007199254740992) {
    id = picId.toString();
  }
  if (id == null) return null;
  return 'https://p1.music.126.net/${_encryptNeteasePicId(id)}/$id.jpg';
}

String? _neteaseCoverUrl(Map<String, dynamic> node) {
  final al = jsonMap(node['al']);
  final album = jsonMap(node['album']);
  final candidates = <Object?>[
    if (al != null) ...[al['picId_str'], al['pic_str'], al['picId'], al['pic']],
    if (album != null) ...[
      album['picId_str'],
      album['pic_str'],
      album['picId'],
      album['pic'],
    ],
    node['picId_str'],
    node['pic_str'],
    node['picId'],
    node['pic'],
  ];
  for (final c in candidates) {
    final url = _neteaseCoverUrlFromPicId(c);
    if (url != null) return url;
  }
  return null;
}

String normalizeKuwoCoverUrlFallback(String url) {
  var out = url.trim().replaceFirst(RegExp(r'^http://'), 'https://');
  if (RegExp(r'^https://zimg\.kuwo\.cn/', caseSensitive: false).hasMatch(out)) {
    return out;
  }
  return out.replaceFirstMapped(
    RegExp(r'^https://[^/]+\.kuwo\.cn/(.+)$', caseSensitive: false),
    (m) => 'https://img3.kuwo.cn/${m.group(1)}',
  );
}

String _normalizeKuwoCoverUrl(String url) {
  final hook = pluginCatalogCoreHooks.normalizeKuwoCoverUrl;
  if (hook != null) {
    try {
      final out = hook(url);
      if (out != null && out.isNotEmpty) return out;
    } catch (e) {
      sharedLogDebug('plugin', 'Core normalizeKuwoCoverUrl 失败，回退 Dart: $e');
    }
  }
  return normalizeKuwoCoverUrlFallback(url);
}

String buildKuwoShortCoverFallback(String short) {
  final normalized = short.replaceFirstMapped(
    RegExp(r'^\d+/'),
    (m) => '500/',
  );
  return 'https://img3.kuwo.cn/star/albumcover/$normalized';
}

String? _buildKuwoShortCover(Object? shortPath) {
  if (shortPath is! String || shortPath.trim().isEmpty) return null;
  var short = shortPath.trim().replaceFirst(RegExp(r'^/+'), '');
  if (short.isEmpty || !short.contains('/')) return null;
  final hook = pluginCatalogCoreHooks.buildKuwoAlbumCoverUrl;
  if (hook != null) {
    try {
      final out = hook(webAlbumpicShort: short, size: 500);
      if (out != null && out.isNotEmpty) return out;
    } catch (e) {
      sharedLogDebug('plugin', 'Core buildKuwoAlbumCoverUrl 失败，回退 Dart: $e');
    }
  }
  return buildKuwoShortCoverFallback(short);
}

bool _looksLikeCoverUrl(Object? v) {
  if (v is! String) return false;
  final s = v.trim();
  return s.startsWith('http') || s.startsWith('//');
}

String? _extractCoverFromNode(Map<String, dynamic> node) {
  final raw = jsonMap(node['rawData']) ?? jsonMap(node['raw']) ?? node;
  final direct = [
    'artwork',
    'cover',
    'coverImg',
    'coverUrl',
    'cover_url',
    'pic',
    'picurl',
    'img',
    'imgurl',
    'imgUrl',
    'albumPic',
    'picture',
  ];
  for (final k in direct) {
    final v = node[k];
    if (_looksLikeCoverUrl(v)) return jsonString(v);
    final rv = raw[k];
    if (_looksLikeCoverUrl(rv)) return jsonString(rv);
  }
  const kwShortKeys = [
    'web_albumpic_short',
    'web_album_pic',
    'album_pic',
    'albumpic_short',
    'albumpic',
  ];
  for (final k in kwShortKeys) {
    final built = _buildKuwoShortCover(node[k]) ?? _buildKuwoShortCover(raw[k]);
    if (built != null) return built;
  }
  for (final key in ['al', 'album']) {
    for (final src in [node[key], raw[key]]) {
      if (src is! Map) continue;
      for (final kk in ['picUrl', 'blurPicUrl']) {
        final u = src[kk];
        if (_looksLikeCoverUrl(u)) return jsonString(u);
      }
    }
  }
  for (final k in ['picUrl', 'coverImgUrl']) {
    final v = node[k];
    if (_looksLikeCoverUrl(v)) return jsonString(v);
    final rv = raw[k];
    if (_looksLikeCoverUrl(rv)) return jsonString(rv);
  }
  final ne = _neteaseCoverUrl(node);
  if (ne != null) return ne;
  if (!identical(raw, node)) {
    final re = _neteaseCoverUrl(raw);
    if (re != null) return re;
  }
  return null;
}

String normalizeCoverUrl(String url) {
  var out = url;
  if (out.startsWith('//')) out = 'https:$out';
  if (out.startsWith('http://')) out = out.replaceFirst('http://', 'https://');
  if (out.contains('kuwo.cn')) out = _normalizeKuwoCoverUrl(out);
  return out;
}

String? extractCover(Map<String, dynamic> item) {
  const nestedKeys = ['song', 'data', 'music', 'musicInfo', 'detail'];
  var url = _extractCoverFromNode(item);
  for (final k in nestedKeys) {
    if (url != null) break;
    final v = item[k];
    if (v is Map) {
      url = _extractCoverFromNode(Map<String, dynamic>.from(v));
    }
  }
  final raw = item['rawData'];
  if (url == null && raw is Map) {
    for (final k in nestedKeys) {
      final v = raw[k];
      if (v is Map) {
        url = _extractCoverFromNode(Map<String, dynamic>.from(v));
        if (url != null) break;
      }
    }
  }
  if (url == null) return null;
  return normalizeCoverUrl(url);
}

String? resolveSongCoverUrl(Map<String, dynamic> item) => extractCover(item);

String? extractAvatar(Map<String, dynamic> item) {
  const candidates = [
    'avatarUrl',
    'avatar',
    'avatar_url',
    'picUrl',
    'pic_url',
    'pic',
    'img1v1Url',
    'headUrl',
    'face',
    'artistPic',
    'coverUrl',
    'img',
  ];
  for (final k in candidates) {
    final v = item[k];
    if (_looksLikeCoverUrl(v)) return jsonString(v);
  }
  return extractCover(item);
}

String extractDescription(Map<String, dynamic> raw) {
  const candidates = [
    'artistDesc',
    'artistIntro',
    'briefDesc',
    'intro',
    'desc',
    'description',
    'profile',
    'bio',
    'biography',
  ];
  for (final k in candidates) {
    final v = raw[k];
    if (v is String && v.trim().isNotEmpty) return v.trim();
    if (v is Map) {
      final inner = extractDescription(Map<String, dynamic>.from(v));
      if (inner.isNotEmpty) return inner;
    }
  }
  return '';
}

int _parseDurationValue(Object? v) {
  if (v == null) return 0;
  if (v is num) {
    if (!v.isFinite || v <= 0) return 0;
    return v >= 60000 ? v.toInt() : (v * 1000).toInt();
  }
  if (v is String) {
    final t = v.trim();
    if (t.isEmpty) return 0;
    if (t.contains(':')) {
      final parts = t.split(':');
      if (parts.length == 2) {
        final m = int.tryParse(parts[0]);
        final s = int.tryParse(parts[1]);
        if (m != null && s != null) return (m * 60 + s) * 1000;
      }
    }
    final n = double.tryParse(t);
    if (n != null && n > 0) return n >= 60000 ? n.toInt() : (n * 1000).toInt();
  }
  return 0;
}

int extractMfDurationMs(Map<String, dynamic> item) {
  const keys = [
    'duration',
    'durationMs',
    'interval',
    'dt',
    'time',
    'length',
    'dur',
    'len',
    'timelength',
    'songTime',
  ];
  for (final k in keys) {
    final ms = _parseDurationValue(item[k]);
    if (ms > 0) return ms;
  }
  for (final nested in ['al', 'album', 'song', 'music', 'data']) {
    final v = item[nested];
    if (v is Map) {
      for (final k in keys) {
        final ms = _parseDurationValue(v[k]);
        if (ms > 0) return ms;
      }
    }
  }
  return 0;
}

PluginSearchResult mfItemToSearchResult(
  Map<String, dynamic> item,
  PluginSource source,
) {
  final id = (item['id'] ?? item['songId'] ?? item['musicId'] ?? '').toString();
  final durationMs = extractMfDurationMs(item);
  final interval = durationMs > 0
      ? '${(durationMs ~/ 60000).toString().padLeft(2, '0')}:'
            '${((durationMs ~/ 1000) % 60).toString().padLeft(2, '0')}'
      : '';
  return PluginSearchResult(
    name: stripHtml(item['title'] ?? item['name'] ?? item['songname'] ?? ''),
    singer: extractArtistText(item),
    albumName: extractAlbumText(item),
    albumId: extractAlbumId(item),
    songmid: id,
    source: item['platform'] is String
        ? jsonString(item['platform'])
        : source.name,
    interval: interval,
    img: extractCover(item),
    songId: item['id'],
    rawData: Map<String, dynamic>.from(item),
  );
}

/// 构造插件队列条目中的 `onlineSongJson`（LX 可带归一化平台键）。
String buildPluginCatalogSongJson(
  PluginSource source,
  PluginSearchResult r, {
  String? sourceKey,
}) => jsonEncode({
  'pluginId': source.id,
  'format': source.format.value,
  if (sourceKey != null && sourceKey.isNotEmpty) 'source': sourceKey,
  'musicInfo': r.toJson(),
});

int parseIntervalMs(String interval) {
  final m = RegExp(r'^(\d+):(\d+)$').firstMatch(interval.trim());
  if (m == null) return 0;
  return (int.parse(m.group(1)!) * 60 + int.parse(m.group(2)!)) * 1000;
}

String? lxPlatformCodeOf(PluginSource source) {
  final srcs = source.sources.map((s) => s.trim().toLowerCase()).toSet();
  final name = source.name.toLowerCase();
  if (srcs.contains('kw') || name.contains('kuwo') || name.contains('酷我')) {
    return 'kw';
  }
  if (srcs.contains('kg') || name.contains('kugou') || name.contains('酷狗')) {
    return 'kg';
  }
  if (srcs.contains('tx') ||
      srcs.contains('qq') ||
      name.contains('qq') ||
      name.contains('企鹅')) {
    return 'tx';
  }
  if (srcs.contains('wy') || name.contains('netease') || name.contains('网易')) {
    return 'wy';
  }
  if (srcs.contains('mg') || name.contains('migu') || name.contains('咪咕')) {
    return 'mg';
  }
  return null;
}

Map<String, String> lxPlatformDisplayNames() => <String, String>{
  'kw': sharedTr('小蜗音乐'),
  'kg': sharedTr('小枸音乐'),
  'tx': sharedTr('小秋音乐'),
  'wy': sharedTr('小芸音乐'),
  'mg': sharedTr('小蜜音乐'),
  'qs': sharedTr('汽水音乐'),
};

String lxPlatformDisplayName(String key) =>
    lxPlatformDisplayNames()[key] ?? key;

String? decodeLxCoverResult(String raw) {
  if (raw.isEmpty || raw == 'null') return null;
  try {
    final v = jsonDecode(raw);
    if (v is String && v.isNotEmpty) return v;
  } catch (_) {
    // 解析兜底：非 JSON 结果回退按原始串处理
  }
  if (raw.startsWith('http')) return raw;
  return null;
}

Future<String?> fetchLxCoverForSong(
  PluginSource source,
  PluginSearchResult r,
) async {
  var platform = r.source.trim().toLowerCase();
  if (!const {'kw', 'kg', 'tx', 'wy', 'mg'}.contains(platform)) {
    platform = lxPlatformCodeOf(source) ?? '';
  }
  if (platform.isEmpty || r.songmid.isEmpty) return null;
  final rid = r.songmid.replaceFirst(
    RegExp(r'^MUSIC_', caseSensitive: false),
    '',
  );
  if (rid.isEmpty) return null;
  final fetcher = pluginCatalogCoreHooks.getLxCover;
  if (fetcher == null) return null;
  try {
    final raw = await fetcher(
      jsonEncode({
        'songmid': rid,
        'source': platform,
        'name': r.name,
        'singer': r.singer,
        'albumName': r.albumName,
        'albumId': r.albumId,
        'albumMid': r.albumMid,
        'hash': r.hash,
        'strMediaMid': r.strMediaMid,
        'songId': r.songId,
        '_types': r.lxTypes,
      }),
    );
    final cover = decodeLxCoverResult(raw);
    if (cover == null || cover.isEmpty) return null;
    return normalizeCoverUrl(cover);
  } catch (e) {
    sharedLogDebug('plugin', '[cover] 获取插件封面失败: $e');
    return null;
  }
}
