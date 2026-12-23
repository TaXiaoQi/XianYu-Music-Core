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

final dbPathProvider = FutureProvider<String>((ref) async {
  final appDir = await _resolveAppDataDir();
  return p.join(appDir, 'library.db');
});

final appDataDirProvider = FutureProvider<String>((ref) async {
  return _resolveAppDataDir();
});

final coverCacheRootProvider = FutureProvider<String>((ref) async {
  final appData = await _resolveAppDataDir();
  final legacy = Directory(p.join(appData, 'covers'));
  if (await legacy.exists()) {
    try {
      await legacy.delete(recursive: true);
    } catch (e) {
      sharedLogWarn('cache', '清理旧封面缓存失败: $e');
    }
  }
  final root = Directory(p.join(appData, 'cover_cache'));
  if (!await root.exists()) await root.create(recursive: true);
  return root.path;
});
