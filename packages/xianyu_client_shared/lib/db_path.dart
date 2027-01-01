import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';

import 'client_hooks.dart';

Future<String> _resolveAppDataDir() async {
  final base = await getApplicationSupportDirectory();
  final dir = p.join(base.path, 'xianyu');
  final d = Directory(dir);
  if (!await d.exists()) await d.create(recursive: true);
  return dir;
}

/// 封面缓存根目录解析（Provider 与启动时同步 AppPaths 共用同一份逻辑）：
/// - iOS：放 `Library/Caches`（不进 iCloud/iTunes 备份，系统存储紧张可回收；
///   封面可随时重建，可安全回收），首次迁移时清掉旧 Support 目录残留；
/// - 其它平台：`appDataDir/cover_cache`（沿用既有位置与历史 covers 目录清理）。
Future<String> resolveCoverCacheRoot(String appDataDir) async {
  if (Platform.isIOS) {
    final cacheBase = await getApplicationCacheDirectory();
    final root = Directory(p.join(cacheBase.path, 'xianyu_cover_cache'));
    if (!await root.exists()) await root.create(recursive: true);
    final legacy = Directory(p.join(appDataDir, 'cover_cache'));
    if (await legacy.exists()) {
      try {
        await legacy.delete(recursive: true);
      } catch (e) {
        sharedLogWarn('cache', '清理旧 iOS 封面缓存目录失败: $e');
      }
    }
    return root.path;
  }
  final legacy = Directory(p.join(appDataDir, 'covers'));
  if (await legacy.exists()) {
    try {
      await legacy.delete(recursive: true);
    } catch (e) {
      sharedLogWarn('cache', '清理旧封面缓存失败: $e');
    }
  }
  final root = Directory(p.join(appDataDir, 'cover_cache'));
  if (!await root.exists()) await root.create(recursive: true);
  return root.path;
}

final dbPathProvider = FutureProvider<String>((ref) async {
  final appDir = await _resolveAppDataDir();
  return p.join(appDir, 'library.db');
});

final appDataDirProvider = FutureProvider<String>((ref) async {
  return _resolveAppDataDir();
});

final coverCacheRootProvider = FutureProvider<String>((ref) async {
  final appData = await _resolveAppDataDir();
  return resolveCoverCacheRoot(appData);
});
