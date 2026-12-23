import 'client_hooks.dart';
import 'plugin_models.dart';

typedef PluginSearchOneFn =
    Future<List<PluginSearchResult>> Function(
      PluginSource source,
      String keyword,
      int limit,
    );
typedef PluginSearchKeyFn =
    Future<List<PluginSearchResult>> Function(
      PluginSource source,
      String key,
      String keyword,
      int limit,
    );

/// 聚合插件搜索：MF 兼容格式走 catalog 搜索，其余按 source keys 调引擎。
Future<List<(PluginSource, List<PluginSearchResult>)>> searchAllPlugins({
  required List<PluginSource> sources,
  required PluginSearchOneFn searchMf,
  required PluginSearchKeyFn searchLx,
  required String keyword,
  int limit = 30,
}) async {
  final results = <(PluginSource, List<PluginSearchResult>)>[];
  final enabled = sources.where((s) => s.enabled).toList();
  for (final source in enabled) {
    if (source.format.usesMfSandbox) {
      try {
        final items = await searchMf(source, keyword, limit);
        if (items.isNotEmpty) results.add((source, items));
      } catch (e) {
        sharedLogDebug('plugin', '插件搜索失败(${source.name}): $e');
      }
      continue;
    }
    final sourceKeys = source.sources.isEmpty
        ? <String>['default']
        : source.sources;
    final merged = <PluginSearchResult>[];
    for (final key in sourceKeys) {
      try {
        final items = await searchLx(source, key, keyword, limit);
        merged.addAll(items);
      } catch (e) {
        sharedLogDebug('plugin', '插件搜索失败(${source.name}/$key): $e');
      }
    }
    if (merged.isNotEmpty) results.add((source, merged));
  }
  return results;
}

/// "mm:ss" 时长转毫秒；格式不匹配返回 0。
int parsePluginIntervalMs(String interval) {
  final parts = interval.split(':');
  if (parts.length == 2) {
    final m = int.tryParse(parts[0]);
    final s = int.tryParse(parts[1]);
    if (m != null && s != null) return (m * 60 + s) * 1000;
  }
  return 0;
}

/// 搜索结果最高可用音质（无损系优先）。
String bestPluginSearchQuality(PluginSearchResult r) {
  for (final q in ['flac', 'hires', 'spatial', '320k', '128k']) {
    if (r.types.any((t) => t['type'] == q)) return q;
  }
  return '320k';
}
