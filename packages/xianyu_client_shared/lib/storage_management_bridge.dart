/// 共享 Dart 包调用各端 FRB 存储绑定的注入桥（与 cloud_bridge.dart 同构）。
/// 各端 RustLib.init 成功后调用一次 [bindStorageRustBridge]。
library;

typedef StorageReportFn = Future<String> Function({required String pathsJson});
typedef StorageClearCategoryFn = Future<String> Function({
  required String pathsJson,
  required String categoryId,
});
typedef StorageClearAllFn = Future<String> Function({required String pathsJson});
typedef StorageVacuumFn = Future<String> Function({required String dbPath});

StorageReportFn? _storageReportHook;
StorageClearCategoryFn? _storageClearCategoryHook;
StorageClearAllFn? _storageClearAllHook;
StorageVacuumFn? _storageVacuumHook;

void bindStorageRustBridge({
  StorageReportFn? storageReport,
  StorageClearCategoryFn? clearStorageCategory,
  StorageClearAllFn? clearAllStorageCaches,
  StorageVacuumFn? vacuumLibraryDb,
}) {
  if (storageReport != null) _storageReportHook = storageReport;
  if (clearStorageCategory != null) {
    _storageClearCategoryHook = clearStorageCategory;
  }
  if (clearAllStorageCaches != null) {
    _storageClearAllHook = clearAllStorageCaches;
  }
  if (vacuumLibraryDb != null) _storageVacuumHook = vacuumLibraryDb;
}

Future<String> sharedStorageReport({required String pathsJson}) {
  final hook = _storageReportHook;
  if (hook == null) throw StateError('Storage report bridge is not bound');
  return hook(pathsJson: pathsJson);
}

Future<String> sharedClearStorageCategory({
  required String pathsJson,
  required String categoryId,
}) {
  final hook = _storageClearCategoryHook;
  if (hook == null) throw StateError('Storage clear category bridge is not bound');
  return hook(pathsJson: pathsJson, categoryId: categoryId);
}

Future<String> sharedClearAllStorageCaches({required String pathsJson}) {
  final hook = _storageClearAllHook;
  if (hook == null) throw StateError('Storage clear all bridge is not bound');
  return hook(pathsJson: pathsJson);
}

Future<String> sharedVacuumLibraryDb({required String dbPath}) {
  final hook = _storageVacuumHook;
  if (hook == null) throw StateError('Storage vacuum bridge is not bound');
  return hook(dbPath: dbPath);
}
