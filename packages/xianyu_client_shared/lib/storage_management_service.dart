import 'dart:convert';

import 'storage_management_bridge.dart';
import 'storage_models.dart';

/// 宿主提供自身缓存路径（返回字段名即 Core `StoragePaths` camelCase 键）。
typedef StoragePathsBuilder = Future<Map<String, String>> Function();

/// 清理后由宿主回收 Dart/平台侧缓存簿记（如 `CacheManager.emptyCache`、内存映射表）。
typedef StorageAfterClearHook = Future<void> Function(String categoryId);

/// 存储管理领域服务：三端 Flutter 宿主共用编排与 JSON 解析，文件扫描与删除全部下沉 Core。
class StorageManagementService {
  StorageManagementService({
    required StoragePathsBuilder buildPaths,
    StorageAfterClearHook? onAfterClear,
  }) : _buildPaths = buildPaths,
       _onAfterClear = onAfterClear;

  final StoragePathsBuilder _buildPaths;
  final StorageAfterClearHook? _onAfterClear;

  /// 拉取全部分类占用汇总。
  Future<StorageReportInfo> loadReport() async {
    final paths = await _buildPaths();
    final raw = await sharedStorageReport(pathsJson: jsonEncode(paths));
    final decoded = jsonDecode(raw);
    if (decoded is! Map) throw const FormatException('storage report is not a map');
    return StorageReportInfo.fromJson(Map<String, dynamic>.from(decoded));
  }

  /// 清理单个缓存分类（`library_db` 等非缓存分类在 Core 侧也会拒绝）。
  Future<StorageClearResultInfo> clearCategory(String categoryId) async {
    final paths = await _buildPaths();
    final raw = await sharedClearStorageCategory(
      pathsJson: jsonEncode(paths),
      categoryId: categoryId,
    );
    final decoded = jsonDecode(raw);
    if (decoded is! Map) throw const FormatException('clear result is not a map');
    final result = StorageClearResultInfo.fromJson(
      Map<String, dynamic>.from(decoded),
    );
    await _runAfterClearHook(categoryId);
    return result;
  }

  /// 一键清理全部安全缓存，再逐项执行宿主侧缓存簿记清理钩子。
  Future<StorageClearAllInfo> clearAll() async {
    final paths = await _buildPaths();
    final raw = await sharedClearAllStorageCaches(pathsJson: jsonEncode(paths));
    final decoded = jsonDecode(raw);
    if (decoded is! Map) throw const FormatException('clear all is not a map');
    final result = StorageClearAllInfo.fromJson(
      Map<String, dynamic>.from(decoded),
    );
    for (final item in result.items) {
      await _runAfterClearHook(item.id);
    }
    return result;
  }

  /// 压缩曲库数据库文件（不删数据）。
  Future<StorageVacuumInfo> vacuumDatabase() async {
    final paths = await _buildPaths();
    final dbPath = paths['dbPath'];
    if (dbPath == null || dbPath.isEmpty) {
      throw StateError('dbPath is missing');
    }
    final raw = await sharedVacuumLibraryDb(dbPath: dbPath);
    final decoded = jsonDecode(raw);
    if (decoded is! Map) throw const FormatException('vacuum result is not a map');
    return StorageVacuumInfo.fromJson(Map<String, dynamic>.from(decoded));
  }

  Future<void> _runAfterClearHook(String categoryId) async {
    final hook = _onAfterClear;
    if (hook == null) return;
    await hook(categoryId);
  }
}
