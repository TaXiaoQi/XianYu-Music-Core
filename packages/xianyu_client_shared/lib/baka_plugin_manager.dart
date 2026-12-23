import 'media_url.dart';
import 'plugin_engine_exceptions.dart';
import 'plugin_models.dart';
import 'plugin_quality_rules.dart';

/// PluginEngine 对 Baka 管理器暴露的最小能力接口（避免共享包反向依赖客户端引擎）。
abstract interface class BakaPluginEngine {
  Map<String, dynamic>? metadataOf(String pluginId);
  Future<Map<String, dynamic>?> ensureLoaded(PluginSource source);
  Map<String, dynamic> prepareMusicItem(
    PluginSource source,
    Map<String, dynamic> songInfo,
  );
  Future<dynamic> call(
    String pluginId,
    String method,
    List<dynamic> args, {
    int timeoutMs,
    Map<String, String>? userVars,
  });
  String? normalizeQuality(dynamic raw);
  List<String> get pluginQualityLadder;
  String pluginQualityString(String q);
  ResolvedMediaUrl? extractPlayableUrl(
    dynamic response, {
    String? requestedKey,
  });
  bool isAuthFailure(String msg);
  String? bakaLegacyQuality(String q);
  List<String> bakaQualityCandidates(
    String preferred,
    String fallback,
    Set<String> declaredKeys,
  );
}

/// baka 模块单例：baka 系插件的能力全部自持（识别/取链/音质/缓存）。
final bakaManager = BakaPluginManager();

class BakaPluginManager {
  BakaPluginManager();

  final Map<String, bool> _cache = {};
  final Map<String, Future<ResolvedMediaUrl?>> _pending = {};
  final Map<String, ResolvedMediaUrl?> _mediaCache = {};
  static const int _mediaCacheMax = 128;

  bool isBakaPlugin(
    BakaPluginEngine engine,
    String pluginId, {
    PluginSource? source,
  }) {
    if (source?.format == PluginFormat.baka) return true;
    final cached = _cache[pluginId];
    if (cached != null) return cached;
    final meta = engine.metadataOf(pluginId);
    if (meta == null) return false;
    final result = _detectBakaPlugin(engine, meta);
    _cache[pluginId] = result;
    return result;
  }

  bool shouldRouteToBaka(BakaPluginEngine engine, PluginSource source) {
    if (source.format == PluginFormat.baka) return true;
    if (source.format == PluginFormat.anime) return false;
    return isBakaPlugin(engine, source.id, source: source);
  }

  bool _detectBakaPlugin(BakaPluginEngine engine, Map<String, dynamic> meta) {
    final methods = meta['_availableMethods'];
    final hasComment = methods is List && methods.contains('getMusicComments');
    final raw = meta['supportedQualities'];
    var hasBakaQuality = false;
    if (raw is List) {
      for (final dq in raw) {
        if (engine.normalizeQuality(dq) != null) {
          hasBakaQuality = true;
          break;
        }
      }
    }
    return hasComment && hasBakaQuality;
  }

  void clearCache([String? pluginId]) {
    if (pluginId == null || pluginId.isEmpty) {
      _cache.clear();
      _mediaCache.clear();
      return;
    }
    _cache.remove(pluginId);
    _mediaCache.removeWhere(
      (k, _) => k == pluginId || k.startsWith('$pluginId|'),
    );
  }

  List<String> getSupportedQualities(
    BakaPluginEngine engine,
    String pluginId,
  ) {
    final raw = engine.metadataOf(pluginId)?['supportedQualities'];
    if (raw is List) {
      final out = <String>{};
      for (final dq in raw) {
        final norm = engine.normalizeQuality(dq);
        if (norm != null) out.add(norm);
      }
      if (out.isNotEmpty) return out.toList();
    }
    return const ['128k', '320k', 'flac'];
  }

  Future<ResolvedMediaUrl?> getMediaSource(
    BakaPluginEngine engine,
    PluginSource source,
    Map<String, dynamic> songInfo, {
    String preferred = '320k',
    String fallback = 'lower',
  }) async {
    await engine.ensureLoaded(source);
    final musicItem = engine.prepareMusicItem(source, songInfo);
    final declaredKeys = _declaredKeysOf(engine, source.id);
    final songId = (musicItem['id'] ?? musicItem['songmid'] ?? '').toString();
    final cacheKey = '${source.id}|$songId|$preferred|$fallback';
    if (_mediaCache.containsKey(cacheKey)) return _mediaCache[cacheKey];
    final existing = _pending[cacheKey];
    if (existing != null) return existing;

    final future = _resolveMediaSource(
      engine,
      source,
      musicItem,
      preferred: preferred,
      fallback: fallback,
      declaredKeys: declaredKeys,
    );
    _pending[cacheKey] = future;
    try {
      final res = await future;
      if (_mediaCache.length >= _mediaCacheMax) {
        _mediaCache.remove(_mediaCache.keys.first);
      }
      _mediaCache[cacheKey] = res;
      return res;
    } finally {
      _pending.remove(cacheKey);
    }
  }

  Set<String> _declaredKeysOf(BakaPluginEngine engine, String pluginId) {
    final declaredKeys = <String>{};
    final declaredRaw = engine.metadataOf(pluginId)?['supportedQualities'];
    if (declaredRaw is List) {
      for (final dq in declaredRaw) {
        final norm = engine.normalizeQuality(dq);
        if (norm != null) declaredKeys.add(norm);
      }
    }
    return declaredKeys;
  }

  Future<ResolvedMediaUrl?> _resolveMediaSource(
    BakaPluginEngine engine,
    PluginSource source,
    Map<String, dynamic> musicItem, {
    required String preferred,
    required String fallback,
    required Set<String> declaredKeys,
  }) async {
    final tryKeys = engine.bakaQualityCandidates(
      preferred,
      fallback,
      declaredKeys,
    );
    final attempted = <String>{};
    for (final qk in tryKeys) {
      final pluginQ = engine.pluginQualityString(qk);
      if (!attempted.add(pluginQ)) continue;
      final url = await _tryOnce(engine, source, musicItem, pluginQ, qk);
      if (url != null) return url;
      final legacy = engine.bakaLegacyQuality(qk);
      if (legacy != null && attempted.add(legacy)) {
        final legacyUrl = await _tryOnce(
          engine,
          source,
          musicItem,
          legacy,
          qk,
        );
        if (legacyUrl != null) return legacyUrl;
      }
    }
    return null;
  }

  Future<ResolvedMediaUrl?> _tryOnce(
    BakaPluginEngine engine,
    PluginSource source,
    Map<String, dynamic> musicItem,
    String pluginQ,
    String requestedKey,
  ) async {
    try {
      final response = await engine.call(source.id, 'getMediaSource', [
        musicItem,
        pluginQ,
      ]);
      return engine.extractPlayableUrl(response, requestedKey: requestedKey);
    } catch (e) {
      final msg = e is PluginEngineException ? e.message : e.toString();
      if (engine.isAuthFailure(msg)) rethrow;
      return null;
    }
  }
}
