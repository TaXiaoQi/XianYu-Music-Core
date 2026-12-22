/// 平台 LX 插件门控的纯规则实现（Mobile / Watch 共用）。
class LxPluginGateEntry {
  const LxPluginGateEntry({
    required this.enabled,
    required this.isLx,
    required this.sources,
    required this.name,
  });

  final bool enabled;
  final bool isLx;
  final List<String> sources;
  final String name;
}

/// 判断某平台是否有已启用的 LX 插件可用。
///
/// 规则：普通平台要求已启用且为 lx 格式并声明该平台 source；
/// 汽水音乐（qishui）额外接受 musicfree/anime 格式且源判定命中汽水。
bool hasEnabledLxPluginForPlatform({
  required Iterable<LxPluginGateEntry> plugins,
  required String platform,
  required bool Function(String name, List<String> sources) isQishuiSource,
}) {
  final enabled = plugins.where((p) => p.enabled);
  if (platform == 'qishui') {
    return enabled.any(
      (p) => p.isLx ? p.sources.contains('qs') : isQishuiSource(p.name, p.sources),
    );
  }
  return enabled.any((p) => p.isLx && p.sources.contains(platform));
}
