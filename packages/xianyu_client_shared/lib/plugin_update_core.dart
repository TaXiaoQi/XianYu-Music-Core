import 'dart:convert';

import 'client_hooks.dart';
import 'json_safe.dart';
import 'plugin_models.dart';
import 'plugin_subscriptions.dart';

/// 插件更新检查结果。
class PluginUpdateCheckResult {
  final bool hasUpdate;
  final String currentVersion;
  final String newVersion;
  final String? newScript;
  final String updateUrl;

  PluginUpdateCheckResult({
    required this.hasUpdate,
    required this.currentVersion,
    required this.newVersion,
    this.newScript,
    required this.updateUrl,
  });
}

// ==================== 版本比较（Core version 对齐 fallback） ====================

const String _numMark = '\u0000';

String _numToken(String digits) => _numMark + BigInt.parse(digits).toString();

bool _isVersionDigit(String c) =>
    c.codeUnitAt(0) >= 0x30 && c.codeUnitAt(0) <= 0x39;

bool _isVersionAlpha(String c) {
  final u = c.toLowerCase().codeUnitAt(0);
  return u >= 0x61 && u <= 0x7a;
}

List<String> _parseVersionTokens(String v) {
  var s = v.trim();
  if (s.isNotEmpty && (s[0] == 'v' || s[0] == 'V')) {
    s = s.substring(1).trimLeft();
  }
  // 数字↔字母边界插点（1.2.3b ≡ 1.2.3.b）
  final buf = StringBuffer();
  for (var i = 0; i < s.length; i++) {
    buf.write(s[i]);
    if (i + 1 < s.length) {
      final isDigitCur = _isVersionDigit(s[i]);
      final isDigitNext = _isVersionDigit(s[i + 1]);
      if ((isDigitCur && _isVersionAlpha(s[i + 1])) ||
          (!isDigitCur && !isDigitNext && _isVersionAlpha(s[i]) &&
              isDigitNext)) {
        buf.write('.');
      }
    }
  }
  return buf
      .toString()
      .split(RegExp(r'[.\-_+]'))
      .where((p) => p.isNotEmpty)
      .map((p) => RegExp(r'^\d+$').hasMatch(p) ? _numToken(p) : p.toLowerCase())
      .toList();
}

int _compareVersionToken(String a, String b) {
  final aNum = a.startsWith(_numMark);
  final bNum = b.startsWith(_numMark);
  if (aNum && bNum) {
    return BigInt.parse(a.substring(1)).compareTo(BigInt.parse(b.substring(1)));
  }
  if (aNum) return 1;
  if (bNum) return -1;
  return a.compareTo(b);
}

/// Dart fallback（与 Core compare_versions 对齐：前缀 v/V 剥一次、
/// 数字↔字母边界插点、[.\-_+] 任意分段、缺段补数值 0、数值恒大于
/// 字符串 token——字母 token 遇缺段补 0 即数值，故 prerelease < stable）。
int comparePluginVersionsFallback(String a, String b) {
  final va = _parseVersionTokens(a);
  final vb = _parseVersionTokens(b);
  final maxLen = va.length > vb.length ? va.length : vb.length;
  for (var i = 0; i < maxLen; i++) {
    final ta = i < va.length ? va[i] : _numToken('0');
    final tb = i < vb.length ? vb[i] : _numToken('0');
    final c = _compareVersionToken(ta, tb);
    if (c != 0) return c;
  }
  return 0;
}

// ==================== MF 脚本版本 / srcUrl fallback 提取 ====================

String? extractMusicFreeVersionFallback(String script) {
  final propMatches = RegExp(
    r'''[{,]\s*version\s*:\s*['"]([^'"]+)['"]''',
  ).allMatches(script);
  if (propMatches.isNotEmpty) return propMatches.last.group(1);
  final match = RegExp(
    r'''version\s*[=:]\s*['"]([^'"]+)['"]''',
  ).firstMatch(script);
  return match?.group(1);
}

String? extractMusicFreeSrcUrlFallback(String script) {
  final propMatches = RegExp(
    r'''[{,]\s*srcUrl\s*:\s*['"]([^'"]+)['"]''',
  ).allMatches(script);
  if (propMatches.isNotEmpty) return propMatches.last.group(1);
  final match = RegExp(
    r'''srcUrl\s*[=:]\s*['"]([^'"]+)['"]''',
  ).firstMatch(script);
  return match?.group(1);
}

// ==================== 订阅解析 / 匹配 / 缓存 ====================

typedef PluginSubscriptionItem = ({
  String url,
  String? version,
  String? name,
});

typedef PluginSubscriptionResolution = ({
  List<PluginSubscriptionItem> items,
  bool isBakav2,
});

/// 本地解析订阅清单（bakav2 端点按 `<订阅URL>&p=<平台>` 拼各平台包地址）。
List<PluginSubscriptionItem> parsePluginSubscriptionItems(
  String content,
  String? subUrl,
) {
  try {
    final json = jsonDecode(content);
    final list = json is List
        ? json
        : (json is Map
              ? (json['plugins'] ??
                    json['plugin'] ??
                    json['packages'] ??
                    json['items'] ??
                    json['providers'] ??
                    json['platforms'] ??
                    json['sources'])
              : null);
    if (list is! List) return <PluginSubscriptionItem>[];
    final isBakav2Url =
        subUrl != null && RegExp(r'/bakav2(\?|$)').hasMatch(subUrl.trim());
    String? joinP(String p) {
      if (subUrl == null) return null;
      final base = subUrl.trim();
      return '$base${base.contains('?') ? '&' : '?'}'
          'p=${Uri.encodeQueryComponent(p)}';
    }

    final out = <PluginSubscriptionItem>[];
    for (final it in list) {
      if (it is! Map) continue;
      final url = jsonNullableString(it['url'])?.trim() ?? '';
      final version = it['version'] is String
          ? jsonString(it['version']).trim()
          : null;
      final name = it['name'] is String ? jsonString(it['name']) : null;
      if (url.isNotEmpty) {
        out.add((url: url, version: version, name: name));
        continue;
      }
      final p =
          (it['p'] ?? it['platform'] ?? it['platformKey'] ?? it['package'])
              .toString()
              .trim();
      if (!isBakav2Url || p.isEmpty) continue;
      final joined = joinP(p);
      if (joined == null) continue;
      out.add((url: joined, version: version, name: name));
    }
    return out;
  } catch (_) {
    // 解析兜底：订阅清单格式异常按空列表处理
    return <PluginSubscriptionItem>[];
  }
}

String stripPluginUrlQuery(String u) {
  try {
    final uri = Uri.parse(u);
    return '${uri.scheme}://${uri.authority}${uri.path}';
  } catch (_) {
    // 解析兜底：URL 解析失败按原串返回
    return u;
  }
}

bool matchPluginSubscriptionItem(
  PluginSubscriptionItem item,
  String filePath,
  String pluginName,
) {
  if (item.url == filePath) return true;
  final itemStrip = stripPluginUrlQuery(item.url);
  final fileStrip = stripPluginUrlQuery(filePath);
  if (itemStrip.isNotEmpty && fileStrip.isNotEmpty && itemStrip == fileStrip) {
    return true;
  }
  final itemName = item.name;
  if (pluginName.isNotEmpty &&
      itemName != null &&
      itemName.trim() == pluginName.trim()) {
    return true;
  }
  return false;
}

/// 订阅条目解析器（可选服务端解析优先 + 5 分钟缓存 + 并发合并）。
class PluginSubscriptionResolver {
  PluginSubscriptionResolver({
    required this.fetchScript,
    this.serverResolve,
  });

  final Future<String?> Function(String url) fetchScript;
  final Future<PluginSubscriptionResolution?> Function(String subUrl)?
  serverResolve;

  final Map<String, ({int at, PluginSubscriptionResolution resolution})>
  _cache = {};
  final Map<String, Future<({int at, PluginSubscriptionResolution resolution})>>
  _fetchInFlight = {};
  static const int _cacheTtlMs = 5 * 60 * 1000;

  Future<PluginSubscriptionResolution> resolve(String subUrl) async {
    final cached = _cache[subUrl];
    if (cached != null &&
        DateTime.now().millisecondsSinceEpoch - cached.at <= _cacheTtlMs) {
      return cached.resolution;
    }
    var inFlight = _fetchInFlight[subUrl];
    if (inFlight == null) {
      inFlight = (() async {
        final server = await serverResolve?.call(subUrl);
        if (server != null) {
          return (
            at: DateTime.now().millisecondsSinceEpoch,
            resolution: server,
          );
        }
        final content = await fetchScript(subUrl);
        return (
          at: DateTime.now().millisecondsSinceEpoch,
          resolution: (
            items: content == null
                ? <PluginSubscriptionItem>[]
                : parsePluginSubscriptionItems(content, subUrl),
            isBakav2: RegExp(r'/bakav2(\?|$)').hasMatch(subUrl.trim()),
          ),
        );
      })();
      _fetchInFlight[subUrl] = inFlight;
    }
    try {
      final entry = await inFlight;
      _cache[subUrl] = entry;
      return entry.resolution;
    } finally {
      _fetchInFlight.remove(subUrl);
    }
  }

  Future<
    ({
      String url,
      String? version,
      String? name,
      String subscriptionUrl,
      bool subscriptionIsBakav2,
    })?
  >
  findPlugin({
    required List<PluginSubscription> subscriptions,
    required String filePath,
    required String pluginName,
  }) async {
    if (filePath.isEmpty || !filePath.startsWith('http')) return null;
    for (final sub in subscriptions) {
      if (sub.url.isEmpty) continue;
      final entry = await resolve(sub.url);
      for (final item in entry.items) {
        if (matchPluginSubscriptionItem(item, filePath, pluginName)) {
          return (
            url: item.url,
            version: item.version,
            name: item.name,
            subscriptionUrl: sub.url,
            subscriptionIsBakav2: entry.isBakav2,
          );
        }
      }
    }
    return null;
  }
}

// ==================== 本地更新检查编排（无服务端依赖部分） ====================

Future<PluginUpdateCheckResult?> resolveLocalPluginUpdateCandidate({
  required PluginSource source,
  required Future<String?> Function(String pluginId) readScript,
  required Future<String?> Function(String url) fetchScript,
  required Future<int> Function(String a, String b) compareVersions,
  required bool Function(String script) isBakaV2PluginScript,
  required Map<String, String> Function(String script) parseLxScriptInfo,
  required String? Function(String script) extractVersion,
  required String? Function(String script) extractSrcUrl,
  required String Function(String script) contentHash,
  String? subscriptionVersion,
  String? subscriptionUpdateUrl,
  bool subscriptionIsBakav2 = false,
  bool subscriptionMigrated = false,
}) async {
  if (subscriptionVersion != null && subscriptionUpdateUrl != null) {
    final formatMigrated =
        subscriptionIsBakav2 && source.format != PluginFormat.baka;
    if (!formatMigrated &&
        await compareVersions(subscriptionVersion, source.version) <= 0) {
      return PluginUpdateCheckResult(
        hasUpdate: false,
        currentVersion: source.version,
        newVersion: subscriptionVersion,
        updateUrl: subscriptionUpdateUrl,
      );
    }
    final newScript = await fetchScript(subscriptionUpdateUrl);
    if (newScript != null &&
        newScript.isNotEmpty &&
        (!formatMigrated ||
            subscriptionMigrated ||
            isBakaV2PluginScript(newScript))) {
      return PluginUpdateCheckResult(
        hasUpdate: true,
        currentVersion: source.version,
        newVersion: subscriptionVersion,
        newScript: newScript,
        updateUrl: subscriptionUpdateUrl,
      );
    }
  }

  String? updateUrl;
  if (source.format.usesMfSandbox) {
    final script = await readScript(source.id);
    if (script != null) updateUrl = extractSrcUrl(script);
    if (updateUrl == null && source.sourceUrl.startsWith('http')) {
      updateUrl = source.sourceUrl;
    }
  } else {
    if (source.sourceUrl.startsWith('http')) {
      updateUrl = source.sourceUrl;
    } else {
      final script = await readScript(source.id);
      if (script != null) {
        final info = parseLxScriptInfo(script);
        final homepage = info['homepage'];
        if (homepage != null && homepage.isNotEmpty) updateUrl = homepage;
      }
    }
  }
  if (updateUrl == null || updateUrl.isEmpty) return null;

  final newScript = await fetchScript(updateUrl);
  if (newScript == null || newScript.isEmpty) return null;

  if (source.format.usesMfSandbox && source.id.isNotEmpty) {
    if (contentHash(newScript) == source.id) {
      return PluginUpdateCheckResult(
        hasUpdate: false,
        currentVersion: source.version,
        newVersion: source.version,
        updateUrl: updateUrl,
      );
    }
  }

  String newVersion = '';
  if (source.format.usesMfSandbox) {
    newVersion = extractVersion(newScript) ?? '';
  } else {
    newVersion = parseLxScriptInfo(newScript)['version'] ?? '';
  }
  if (newVersion.isEmpty) return null;

  final targetIsBakav2 = source.format.usesMfSandbox
      ? isBakaV2PluginScript(newScript)
      : false;
  final formatMigrated = targetIsBakav2 && source.format != PluginFormat.baka;
  final hasUpdate =
      formatMigrated ||
      await compareVersions(newVersion, source.version) > 0;
  return PluginUpdateCheckResult(
    hasUpdate: hasUpdate,
    currentVersion: source.version,
    newVersion: newVersion,
    newScript: hasUpdate ? newScript : null,
    updateUrl: updateUrl,
  );
}
