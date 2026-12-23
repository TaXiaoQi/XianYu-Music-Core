import 'dart:convert';

import 'client_hooks.dart';
import 'json_safe.dart';
import 'media_url.dart';
import 'plugin_engine_exceptions.dart';
import 'plugin_host_fallback.dart';
import 'plugin_models.dart';

// ==================== 失败熔断 / 鉴权判定 ====================

const int pluginFailureAuthBanThreshold = 5;
const Duration pluginFailureAuthBanTtlBase = Duration(seconds: 30);
const Duration pluginFailureAuthBanTtlMax = Duration(seconds: 600);
const Duration pluginFailureDeterministicBanTtl = Duration(seconds: 60);
const Duration pluginFailureCapabilityBanTtl = Duration(seconds: 60);

/// 指数退避：30s → 1m → 2m → … → 600s 封顶（Core failure_ledger ban_ttl 表）。
Duration pluginFailureAuthBanTtlForStreak(int streak) {
  if (streak < pluginFailureAuthBanThreshold) return Duration.zero;
  final doublings = (streak - pluginFailureAuthBanThreshold).clamp(0, 8);
  final secs = pluginFailureAuthBanTtlBase.inSeconds << doublings;
  return secs >= pluginFailureAuthBanTtlMax.inSeconds
      ? pluginFailureAuthBanTtlMax
      : Duration(seconds: secs);
}

const List<String> pluginAuthFailPatternsFallback = [
  r'API密钥',
  r'API\s*key',
  r'api[_\s-]?secret',
  r'卡密',
  r'\b40[13]\b',
  r'鉴权失效已临时熔断',
];

const List<String> pluginCapabilityPatternsFallback = [
  r'不支持该平台',
  r'不支持.{0,8}音质',
  r'音质.{0,8}不支持',
  r'无此音质',
  r'未开放平台',
];

const List<String> pluginPlatformBannedPatternsFallback = [
  r'不支持该平台',
  r'未开放平台',
];

const List<String> pluginDeterministicFailurePatternsFallback = [
  r'block\s*ip',
  r'插件实例不存在',
];

const List<String> pluginQualityBannedPatternsFallback = [r'无此音质'];

const List<String> pluginQualityUnsupportedPatternsFallback = [
  r'不支持.*音质',
  r'音质.*不支持',
  r'quality.*not\s+support',
  r'not\s+support.*quality',
];

const List<String> pluginSongLevelErrorPatternsFallback = [
  r'歌曲不存在',
  r'歌曲已下架',
  r'已?下架',
  r'版权.{0,4}(限制|保护|原因)',
  r'需要?登录',
  r'地区限制',
  r'需要?\s*(VIP|会员|付费)',
  r'VIP歌曲',
  r'会员歌曲',
  r'付费歌曲',
  r'无版权',
  r'暂无版权',
];

/// Core 错误正则取表钩子：kind 为统一 snake_case
/// （auth_fail/capability/platform_banned/deterministic_failure/
/// quality_banned/quality_unsupported）。返回 null/空时回退内置常量。
typedef PluginErrorPatternsFn = List<String>? Function(String kind);

bool matchPluginErrorPatterns(
  String message,
  List<String>? patterns,
  List<String> fallback,
) {
  final list = (patterns == null || patterns.isEmpty) ? fallback : patterns;
  for (final pattern in list) {
    if (RegExp(pattern, caseSensitive: false).hasMatch(message)) return true;
  }
  return false;
}

bool isPluginSongLevelError(
  String message, {
  List<String>? patterns,
}) => matchPluginErrorPatterns(
  message,
  patterns,
  pluginSongLevelErrorPatternsFallback,
);

/// 插件失败策略：鉴权熔断、能力缺失与确定性失败负缓存。
class PluginEngineCircuit {
  PluginEngineCircuit({PluginErrorPatternsFn? patternProvider})
    : _patternProvider = patternProvider;

  final PluginErrorPatternsFn? _patternProvider;

  final Map<String, DateTime> authBannedUntil = {};
  final Map<String, int> authFailStreak = {};
  final Map<String, DateTime> deterministicBannedUntil = {};
  final Map<String, DateTime> capabilityBannedUntil = {};

  static Duration banTtlFor(int streak) => pluginFailureAuthBanTtlForStreak(streak);

  List<String>? _corePatterns(String kind) {
    try {
      return _patternProvider?.call(kind);
    } catch (e) {
      sharedLogDebug('plugin', 'Core 错误正则取表失败($kind): $e');
      return null;
    }
  }

  List<String> _patterns(String kind, List<String> fallback) =>
      _corePatterns(kind) ?? fallback;

  bool isAuthFailureMessage(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('auth_fail'),
    pluginAuthFailPatternsFallback,
  );

  bool isCapabilityFailureMessage(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('capability'),
    pluginCapabilityPatternsFallback,
  );

  bool isPlatformUnsupportedMessage(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('platform_banned'),
    pluginPlatformBannedPatternsFallback,
  );

  bool isUnsupportedQualityError(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('quality_unsupported'),
    pluginQualityUnsupportedPatternsFallback,
  );

  bool _isDeterministicFailureMessage(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('deterministic_failure'),
    pluginDeterministicFailurePatternsFallback,
  );

  bool _isQualityBannedMessage(String msg) => matchPluginErrorPatterns(
    msg,
    _corePatterns('quality_banned'),
    pluginQualityBannedPatternsFallback,
  );

  String banWaitLabel(DateTime until) {
    final secs = until.difference(DateTime.now()).inSeconds.clamp(1, 3600);
    if (secs < 60) return '$secs 秒';
    return '${(secs / 60).ceil()} 分钟';
  }

  bool isAuthBanned(String pluginId) {
    final until = authBannedUntil[pluginId];
    if (until == null) return false;
    if (DateTime.now().isAfter(until)) {
      authBannedUntil.remove(pluginId);
      authFailStreak[pluginId] = 0;
      return false;
    }
    return true;
  }

  void markAuthFailure(String pluginId, String msg) {
    // 能力型报错：与鉴权无关，不计入鉴权熔断
    if (isCapabilityFailureMessage(msg)) return;
    // 熔断期间被挡住的重试不刷新截止时间
    if (isAuthBanned(pluginId)) return;
    final streak = (authFailStreak[pluginId] ?? 0) + 1;
    authFailStreak[pluginId] = streak;
    if (streak >= pluginFailureAuthBanThreshold) {
      final ttl = banTtlFor(streak);
      authBannedUntil[pluginId] = DateTime.now().add(ttl);
      final waitLabel = banWaitLabel(authBannedUntil[pluginId]!);
      sharedLogWarn(
        'plugin',
        '[$pluginId] 鉴权连续失败 $streak 次，熔断 $waitLabel: $msg',
      );
    }
  }

  void resetAuthStreak(String pluginId) {
    authFailStreak[pluginId] = 0;
  }

  bool isDeterministicBanned(String pluginId) {
    final until = deterministicBannedUntil[pluginId];
    if (until == null) return false;
    if (DateTime.now().isAfter(until)) {
      deterministicBannedUntil.remove(pluginId);
      return false;
    }
    return true;
  }

  void markDeterministicFailure(String pluginId, String msg) {
    if (!_isDeterministicFailureMessage(msg)) return;
    if (isDeterministicBanned(pluginId)) return;
    deterministicBannedUntil[pluginId] = DateTime.now().add(
      pluginFailureDeterministicBanTtl,
    );
    final brief = msg.length > 40 ? '${msg.substring(0, 40)}…' : msg;
    sharedLogWarn(
      'plugin',
      '[$pluginId] 确定性失败（$brief），'
          '${pluginFailureDeterministicBanTtl.inSeconds} 秒内跳过该插件',
    );
  }

  void clearDeterministicBan(String pluginId) {
    deterministicBannedUntil.remove(pluginId);
  }

  bool isCapabilityBanned(String pluginId, String platform, String quality) {
    final now = DateTime.now();
    capabilityBannedUntil.removeWhere((_, until) => now.isAfter(until));
    if (capabilityBannedUntil.containsKey('$pluginId|$platform')) return true;
    if (quality.isNotEmpty &&
        capabilityBannedUntil.containsKey('$pluginId|$platform|$quality')) {
      return true;
    }
    return false;
  }

  void markCapabilityFailure(
    String pluginId,
    String platform,
    String quality,
    String msg,
  ) {
    if (platform.isEmpty) return;
    // 平台级优先判定：卡密类报错常写「不支持该平台或音质」
    final key = isPlatformUnsupportedMessage(msg)
        ? '$pluginId|$platform'
        : (quality.isNotEmpty &&
              (isUnsupportedQualityError(msg) || _isQualityBannedMessage(msg)))
        ? '$pluginId|$platform|$quality'
        : '';
    if (key.isEmpty || capabilityBannedUntil.containsKey(key)) return;
    capabilityBannedUntil[key] = DateTime.now().add(
      pluginFailureCapabilityBanTtl,
    );
    final brief = msg.length > 40 ? '${msg.substring(0, 40)}…' : msg;
    sharedLogWarn(
      'plugin',
      '[$pluginId] 能力缺失（$brief），'
          '${pluginFailureCapabilityBanTtl.inSeconds} 秒内跳过同平台/档位请求',
    );
  }
}

// ==================== LX 请求编排 ====================

/// LX 协议单次请求编排：启用/加载检查 → 确定性/能力失败短路 →
/// 调沙箱 request → 成功解禁 / 失败记账 → 歌词不支持/歌曲级错误分流。
/// 两端差异（ensureLoaded、call、歌曲级错误规则、日志）由调用方注入。
Future<dynamic> runPluginLxRequest({
  required PluginSource source,
  required String action,
  required Map<String, dynamic> data,
  required int timeoutMs,
  required PluginEngineCircuit circuit,
  required Future<Map<String, dynamic>?> Function() ensureLoaded,
  required Future<dynamic> Function(
    String pluginId,
    String method,
    List<dynamic> args, {
    int timeoutMs,
  })
  call,
  required bool Function(String message) isSongLevelError,
}) async {
  if (!source.enabled) return null;
  final info = await ensureLoaded();
  if (info == null) {
    sharedLogWarn(
      'plugin',
      '[lxRequest] ${source.name}/$action 跳过：插件未加载或未启用',
    );
    return null;
  }
  final platformKey = (data['source'] ?? '').toString();
  final qualityKey = (data['type'] ?? '').toString();
  // 确定性失败负缓存短路（仅 musicUrl：歌词/封面与音质阶梯无关）
  if (action == 'musicUrl' &&
      (circuit.isDeterministicBanned(source.id) ||
          circuit.isCapabilityBanned(source.id, platformKey, qualityKey))) {
    sharedLogDebug(
      'plugin',
      '[lxRequest] ${source.name}/$action 短路：失败冷却中 '
          '($platformKey/$qualityKey)',
    );
    return null;
  }
  try {
    final response = await call(source.id, 'request', [
      {
        'source': data['source'],
        'action': action,
        'info': {
          'type': data['type'],
          'quality': data['type'],
          'musicInfo': data['musicInfo'],
        },
      },
    ], timeoutMs: timeoutMs);
    // 请求成功说明插件实例存活且链路可用：解除插件级确定性失败冷却
    circuit.clearDeterministicBan(source.id);
    sharedLogDebug(
      'plugin',
      '[lxRequest] ${source.name}/$action source=${data['source']} '
          'type=${data['type']} 完成',
    );
    return response;
  } catch (e) {
    final msg = e is PluginEngineException ? e.message : e.toString();
    sharedLogWarn('plugin', '[lxRequest] ${source.name}/$action 失败: $msg');
    // 失败记账（仅 musicUrl）：命中确定性/能力型特征才生效
    if (action == 'musicUrl') {
      circuit.markDeterministicFailure(source.id, msg);
      circuit.markCapabilityFailure(source.id, platformKey, qualityKey, msg);
    }
    if (action == 'lyric' &&
        RegExp(
          r'action\s+not\s+support|not\s+support',
          caseSensitive: false,
        ).hasMatch(msg)) {
      return null;
    }
    if (action == 'musicUrl' && isSongLevelError(msg)) {
      throw LxSongLevelError(msg);
    }
    return null;
  }
}

// ==================== 脚本格式检测 / 头解析 ====================

/// 服务端下发的 lx 识别规则条目。
typedef PluginLxScriptPattern = ({String pattern, String? require});

bool pluginScriptIsLx(
  String script, {
  List<PluginLxScriptPattern> lxPatterns = const [],
}) {
  final trimmed = script.trim();
  final hasMusicFreeExport =
      RegExp(r'\bmodule\.exports\s*[.=]').hasMatch(trimmed) ||
      RegExp(r'\bexports\s*\.\s*default\s*=').hasMatch(trimmed);
  final hasMusicFreePlatform = RegExp(
    r"""\bplatform\s*[=:]\s*['"]""",
  ).hasMatch(trimmed);
  final hasMusicFreeSearch = RegExp(
    r"""\bsearch\s*[=:]\s*function|\.search\s*=\s*(async\s+)?\(""",
  ).hasMatch(trimmed);
  if (hasMusicFreeExport || (hasMusicFreePlatform && hasMusicFreeSearch)) {
    return false;
  }
  // 服务端下发规则优先（plugin_format_rules.lxPatterns）
  if (lxPatterns.isNotEmpty) {
    for (final r in lxPatterns) {
      if (!RegExp(r.pattern).hasMatch(trimmed)) continue;
      if (r.require != null && !RegExp(r.require!).hasMatch(trimmed)) {
        continue;
      }
      return true;
    }
    return false;
  }
  if (RegExp(r'\blx\s*\.\s*(on|send)\s*\(').hasMatch(trimmed)) return true;
  if (RegExp(r'EVENT_NAMES\s*\.\s*request').hasMatch(trimmed)) return true;
  if (RegExp(r"""globalThis\s*\[\s*['"]lx['"]\s*]""").hasMatch(trimmed)) {
    return true;
  }
  if (RegExp(r'globalThis\s*\.\s*lx\b').hasMatch(trimmed)) return true;
  if (RegExp(r'globalThis').hasMatch(trimmed) &&
      RegExp(r'\bEVENT_NAMES\b').hasMatch(trimmed)) {
    return true;
  }
  if (RegExp(r'SERVER_SCRIPT_CONFIG').hasMatch(trimmed)) return true;
  if (RegExp(
    r'\\u0053\\u0043\\u0052\\u0049\\u0050\\u0054\\u005f\\u004d\\u0044\\u0035',
  ).hasMatch(trimmed)) {
    return true;
  }
  if (RegExp(r'\\u006c\\u0078').hasMatch(trimmed) &&
      RegExp(
        r'\\u0067\\u006c\\u006f\\u0062\\u0061\\u006c\\u0054\\u0068\\u0069\\u0073',
      ).hasMatch(trimmed)) {
    return true;
  }
  // 新一代 VM 加壳混淆插件：明文模板常量 SCRIPT_MD5 / MUSIC_QUALITY
  if (RegExp(r'SCRIPT_MD5|MUSIC_QUALITY\s*=').hasMatch(trimmed)) {
    return true;
  }
  return false;
}

bool pluginScriptIsAnime(String script) =>
    RegExp(r"""["']animemusic\/1["']""").hasMatch(script);

/// Baka V2 插件首行标记判定。
/// [exact] 为 true 时按首行精确相等（Watch 既有语义，允许 BOM/\r）；
/// 否则按正则匹配（Mobile 语义，支持服务端下发 bakaV2Marker 正则）。
bool pluginScriptIsBakaV2(
  String script, {
  String? marker,
  bool exact = false,
}) {
  final m = (marker ?? '').trim();
  if (exact) {
    final body = script.startsWith('\uFEFF') ? script.substring(1) : script;
    final nl = body.indexOf('\n');
    final first = nl < 0 ? body : body.substring(0, nl);
    final effective = m.isNotEmpty ? m : '// @baka-provider 2';
    return first.replaceAll('\r', '') == effective;
  }
  RegExp? markerRe;
  if (m.isNotEmpty) {
    try {
      markerRe = RegExp(m);
    } catch (_) {
      // 下发标记非法：保留内置默认
      markerRe = null;
    }
  }
  final re = markerRe ?? RegExp(r'^//\s*@baka-provider\s+2');
  final body = script.trim();
  final nl = body.indexOf('\n');
  final first = (nl < 0 ? body : body.substring(0, nl)).trim();
  return re.hasMatch(first);
}

Map<String, String> pluginParseLxScriptInfo(String script) {
  final match = RegExp(r'^/\*[\S|\s]+?\*/').firstMatch(script);
  final result = <String, String>{};
  if (match == null) return result;
  final header = match.group(0)!;
  final rxp = RegExp(r'^\s?\*\s?@(\w+)\s(.+)$');
  for (final line in header.split(RegExp(r'\r?\n'))) {
    final m = rxp.firstMatch(line);
    if (m == null) continue;
    result[m.group(1)!] = m.group(2)!.trim();
  }
  return result;
}

// ==================== 歌词归一化 ====================

/// 是否为未解密的加密歌词密文（Baka crypt:1 返回 QRC/e-lrc hex 密文）。
bool pluginLyricLooksEncrypted(String text) {
  final t = text.replaceAll(RegExp(r'\s'), '');
  if (t.length < 48) return false;
  final nonHex = t.replaceAll(RegExp(r'[0-9A-Fa-f]'), '').length;
  return nonHex <= t.length * 0.05 &&
      !RegExp(r'\[\d{1,3}:\d{2}').hasMatch(text);
}

String _pickLyricString(List<dynamic> values) {
  for (final v in values) {
    if (v is String && v.isNotEmpty) return v;
  }
  return '';
}

/// 插件歌词响应归一化（字符串 / Map 多字段兼容）。
/// [decryptEncrypted] 为 true 时对密文主文/译文/罗马音调用 [decryptLyric]
/// 解密（Watch 既有行为）；移动端仅原样归一。
Future<Map<String, dynamic>?> normalizePluginLyricResponse(
  dynamic response, {
  bool decryptEncrypted = false,
  Future<String?> Function(String hex)? decryptLyric,
}) async {
  if (response == null) return null;
  if (response is String) {
    final text = response.trim();
    return text.isEmpty
        ? null
        : {
            'lyric': text,
            'tlyric': null,
            'rlyric': null,
            'lxlyric': null,
            'yrc': null,
            'qrc': null,
            'eslrc': null,
          };
  }
  if (response is! Map) return null;
  final obj = jsonMap(response) ?? const <String, dynamic>{};
  final mainRaw = _pickLyricString([obj['lyric'], obj['rawLrc'], obj['lrc']]);
  final encrypted = decryptEncrypted && pluginLyricLooksEncrypted(mainRaw);
  final lyric = encrypted ? '' : mainRaw;
  var tlyric = _pickLyricString([
    obj['tlyric'],
    obj['translation'],
    obj['translateLyric'],
  ]);
  var rlyric = _pickLyricString([obj['rlyric'], obj['romanization']]);
  final lxlyric = _pickLyricString([obj['lxlyric']]);
  final yrc = _pickLyricString([obj['yrc']]);
  var qrc = _pickLyricString([obj['qrc']]);
  final eslrc = _pickLyricString([
    obj['eslrc'],
    obj['enhancedLrc'],
    obj['enh_lrc'],
  ]);
  if (encrypted) {
    final decrypt = decryptLyric;
    final decrypted = decrypt == null ? null : await decrypt(mainRaw);
    if (decrypted != null && decrypted.trim().isNotEmpty) {
      qrc = decrypted;
      if (tlyric.isNotEmpty &&
          pluginLyricLooksEncrypted(tlyric) &&
          decrypt != null) {
        tlyric = await decrypt(tlyric) ?? '';
      }
      if (rlyric.isNotEmpty &&
          pluginLyricLooksEncrypted(rlyric) &&
          decrypt != null) {
        rlyric = await decrypt(rlyric) ?? '';
      }
    } else {
      tlyric = '';
      rlyric = '';
    }
  }
  if (lyric.isEmpty &&
      lxlyric.isEmpty &&
      yrc.isEmpty &&
      qrc.isEmpty &&
      eslrc.isEmpty) {
    return null;
  }
  return {
    'lyric': lyric,
    'tlyric': tlyric.isEmpty ? null : tlyric,
    'rlyric': rlyric.isEmpty ? null : rlyric,
    'lxlyric': lxlyric.isEmpty ? null : lxlyric,
    'yrc': yrc.isEmpty ? null : yrc,
    'qrc': qrc.isEmpty ? null : qrc,
    'eslrc': eslrc.isEmpty ? null : eslrc,
  };
}

// ==================== MusicFree 直链归一化与候选编排 ====================

typedef PluginQualityNormalizerFn = String? Function(dynamic raw);
typedef PluginMfPlayableExtractorFn =
    ResolvedMediaUrl? Function(dynamic response, {String? requestedKey});

/// 从 MusicFree getMediaSource 返回值提取可播放地址（字符串/Map 兼容）。
ResolvedMediaUrl? extractPluginMfPlayableUrl(
  dynamic response, {
  String? requestedKey,
  required PluginQualityNormalizerFn normalizeQuality,
}) {
  if (response == null) return null;
  bool notQqTrial(String url) => !isQqTrialMediaUrl(url);
  final requestedNorm = requestedKey == null
      ? null
      : normalizeQuality(requestedKey);
  if (response is String) {
    return response.isNotEmpty &&
            response.length <= 2048 &&
            RegExp(r'^https?:').hasMatch(response) &&
            notQqTrial(response)
        ? ResolvedMediaUrl(url: response, quality: requestedNorm)
        : null;
  }
  if (response is Map) {
    final obj = jsonMap(response) ?? const <String, dynamic>{};
    final url = jsonNullableString(obj['url'] ?? obj['link'] ?? obj['playUrl']);
    if (url != null &&
        url.isNotEmpty &&
        url.length <= 2048 &&
        RegExp(r'^https?:').hasMatch(url) &&
        notQqTrial(url)) {
      String? reported;
      final qField = obj['quality'] ?? obj['type'] ?? obj['actualQuality'];
      if (qField is String && qField.isNotEmpty) {
        reported = normalizeQuality(qField);
      }
      final h = obj['headers'];
      // ekey（QMC2，base64）与 cek（CENC，32-hex）是两种加密体系，必须分开提取
      final ekey = jsonNullableString(obj['ekey']);
      final cek = jsonNullableString(obj['cek']);
      return ResolvedMediaUrl(
        url: url,
        headers: jsonStringMap(h),
        quality: reported ?? requestedNorm,
        ekey: (ekey != null && ekey.isNotEmpty) ? ekey : null,
        cek: (cek != null && cek.isNotEmpty) ? cek : null,
      );
    }
  }
  return null;
}

/// MusicFree 原生取链编排（候选音质循环 → 不支持档位时原生候选 → 重试）。
/// 两端差异（错误文案、日志、ensureLoaded 空值策略）由回调注入。
Future<ResolvedMediaUrl?> resolvePluginMusicFreeMediaUrl({
  required String pluginName,
  required Future<dynamic> Function(
    String pluginId,
    String method,
    List<dynamic> args,
  )
  call,
  required Map<String, dynamic> Function() buildMusicItem,
  required Set<String> declaredKeys,
  required String preferred,
  required String fallback,
  required List<String> Function(String preferred, String fallback, Set<String> declaredKeys)
  qualityCandidates,
  required Future<List<String>> Function(
    String preferred,
    String fallback,
    Set<String> declaredKeys,
  )
  nativeCandidates,
  required PluginMfPlayableExtractorFn extractPlayableUrl,
  required bool Function(String msg) isUnsupportedQualityError,
  required bool Function(String msg) isAuthFailure,
  void Function(String msg)? logDebug,
}) async {
  final musicItem = buildMusicItem();
  Future<dynamic> callWithRetry(String q) async {
    try {
      return await call(
        pluginName,
        'getMediaSource',
        [musicItem, q],
      );
    } catch (e) {
      final msg = e is PluginEngineException ? e.message : e.toString();
      if (isUnsupportedQualityError(msg)) rethrow;
      // 鉴权失效不重试，直接抛出
      if (isAuthFailure(msg)) rethrow;
      await Future<void>.delayed(const Duration(milliseconds: 800));
      return call(pluginName, 'getMediaSource', [musicItem, q]);
    }
  }

  final tryQs = qualityCandidates(preferred, fallback, declaredKeys);
  var unsupportedQuality = false;
  for (final q in tryQs) {
    try {
      final response = await callWithRetry(q);
      final url = extractPlayableUrl(response, requestedKey: q);
      if (url != null) return url;
    } catch (e) {
      final msg = e is PluginEngineException ? e.message : e.toString();
      if (isUnsupportedQualityError(msg)) unsupportedQuality = true;
      if (isAuthFailure(msg)) rethrow;
    }
  }

  if (unsupportedQuality) {
    final tried = tryQs.toSet();
    for (final q in await nativeCandidates(preferred, fallback, declaredKeys)) {
      if (tried.contains(q)) continue;
      try {
        final response = await callWithRetry(q);
        final url = extractPlayableUrl(response, requestedKey: q);
        if (url != null) return url;
      } catch (e) {
        logDebug?.call('备选音质 $q 失败: $e');
      }
    }
  }
  return null;
}

// ==================== LX 直链解析纯规则 ====================

String pluginLxQualityKeyFor(String q) => q == 'mgg' ? '128k' : q;

String pluginLxCacheSongIdFallback(
  Map<String, dynamic> songInfo,
  String quality,
) {
  final songmid = songInfo['songmid']?.toString() ?? '';
  switch (songInfo['source']?.toString() ?? '') {
    case 'kg':
      final types = songInfo['_types'];
      if (types is Map) {
        final entry = types[pluginLxQualityKeyFor(quality)];
        final hash = entry is Map ? entry['hash'] : null;
        if (hash is String && hash.isNotEmpty) return hash;
      }
      final hash = songInfo['hash'];
      return hash is String && hash.isNotEmpty ? hash : songmid;
    case 'mg':
      final cid = songInfo['copyrightId'];
      return cid is String && cid.isNotEmpty ? cid : songmid;
    default:
      return songmid;
  }
}

String _kgHashFieldOf(Map<String, dynamic> songInfo, String field) {
  final v = songInfo[field];
  return v is String ? v.trim() : '';
}

/// kg 源按请求档位改写 hash（对齐桌面端 lxUrlResolver.withKgQualityHash）。
Map<String, dynamic> pluginKgQualityHashSongInfoFallback(
  Map<String, dynamic> songInfo,
  String quality,
) {
  String selected = '';
  final types = songInfo['_types'];
  if (types is Map) {
    final entry = types[pluginLxQualityKeyFor(quality)];
    if (entry is Map) {
      final hash = entry['hash'];
      if (hash is String && hash.trim().isNotEmpty) selected = hash.trim();
    }
  }
  if (selected.isEmpty) {
    switch (quality) {
      case '320k':
        selected = _kgHashFieldOf(songInfo, '320hash');
        break;
      case 'flac':
        selected = _kgHashFieldOf(songInfo, 'sqhash');
        if (selected.isEmpty) selected = _kgHashFieldOf(songInfo, 'SQFileHash');
        break;
      case 'flac24bit':
      case 'hires':
      case 'master':
      case 'vinyl':
      case 'dolby':
      case 'dts':
      case 'atmos':
      case 'atmos_plus':
      case 'atmos_pro':
        selected = _kgHashFieldOf(songInfo, 'ResFileHash');
        if (selected.isEmpty) {
          selected = _kgHashFieldOf(songInfo, 'origin_hash');
        }
        if (selected.isEmpty) selected = _kgHashFieldOf(songInfo, 'sqhash');
        if (selected.isEmpty) selected = _kgHashFieldOf(songInfo, 'SQFileHash');
        break;
      default:
        // 128k/192k/mgg 走默认 hash，无需改写
        return songInfo;
    }
  }
  if (selected.isEmpty) return songInfo;

  final adapted = Map<String, dynamic>.of(songInfo);
  adapted['hash'] = selected;
  switch (quality) {
    case '128k':
    case '192k':
    case 'mgg':
      adapted['sqhash'] = null;
      adapted['ResFileHash'] = null;
      break;
    case '320k':
      adapted['320hash'] = selected;
      adapted['sqhash'] = null;
      adapted['ResFileHash'] = null;
      break;
    case 'flac':
      adapted['sqhash'] = selected;
      break;
    default:
      adapted['ResFileHash'] = selected;
      adapted['sqhash'] = selected;
  }
  return adapted;
}

/// 从错误文案解析插件自报支持的档位（Dart fallback 实现）。
List<String> parsePluginSupportedQualitiesFallback(
  String message, {
  required List<String> ladder,
}) {
  // 必须排除「不支持的音质: 192k」这半句
  final m = RegExp(
    r'(?<!不)支持(?:的)?音质[:：]?\s*([^\n]*)',
    caseSensitive: false,
  ).firstMatch(message);
  if (m == null) return const [];
  final raw = m.group(1) ?? '';
  final found = <String>[];
  final seen = <String>{};
  for (final token in raw.split(RegExp(r'[,，、/\s]+'))) {
    final q = token.trim().toLowerCase();
    if (q.isEmpty) continue;
    if (!ladder.contains(q)) continue;
    if (seen.add(q)) found.add(q);
  }
  return found;
}

/// 按用户偏好从插件自报可用档位里挑一个（Dart fallback 实现）。
String? pickPluginSupportedQualityFallback(
  String preferred,
  String fallback,
  List<String> supported, {
  required List<String> ladder,
}) {
  if (supported.isEmpty) return null;
  final byRank = supported.toSet().toList()
    ..sort((a, b) => ladder.indexOf(a) - ladder.indexOf(b));
  final prefRank = ladder.indexOf(preferred);
  if (prefRank < 0) return byRank.last;
  if (fallback == 'higher') {
    for (final q in byRank) {
      if (ladder.indexOf(q) > prefRank) return q;
    }
  } else {
    for (final q in byRank.reversed) {
      if (ladder.indexOf(q) < prefRank) return q;
    }
  }
  // 偏好方向没有可用档位：退到最高可用档
  return byRank.last;
}

/// JSON 兜底解析（保持旧代码对非法输入的静默回退语义）。
dynamic tryJsonDecodeOrNull(String raw) {
  try {
    return jsonDecode(raw);
  } catch (_) {
    // 解析兜底：非法 JSON 返回 null，由调用方走默认值
    return null;
  }
}
