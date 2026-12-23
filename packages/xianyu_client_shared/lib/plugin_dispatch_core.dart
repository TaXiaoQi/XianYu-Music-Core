import 'media_url.dart';

/// 插件取链路由：baka 系走 baka 实现，其余走 MF 引擎实现。
Future<ResolvedMediaUrl?> dispatchPluginMediaUrl({
  required bool routeToBaka,
  required Future<ResolvedMediaUrl?> Function() getBakaUrl,
  required Future<ResolvedMediaUrl?> Function() getMfUrl,
}) => routeToBaka ? getBakaUrl() : getMfUrl();
