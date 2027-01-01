/// 存储分类占用模型（字段与 Core `storage_manager` serde camelCase 一一对应）。
class StorageCategoryInfo {
  const StorageCategoryInfo({
    required this.id,
    required this.group,
    required this.kind,
    required this.clearable,
    required this.includeInClearAll,
    required this.bytes,
    required this.files,
  });

  final String id;
  final String group;
  final String kind;
  final bool clearable;
  final bool includeInClearAll;
  final int bytes;
  final int files;

  bool get isFileKind => kind == 'file';

  StorageCategoryInfo copyWith({int? bytes, int? files}) => StorageCategoryInfo(
    id: id,
    group: group,
    kind: kind,
    clearable: clearable,
    includeInClearAll: includeInClearAll,
    bytes: bytes ?? this.bytes,
    files: files ?? this.files,
  );

  factory StorageCategoryInfo.fromJson(Map<String, dynamic> json) =>
      StorageCategoryInfo(
        id: _asString(json['id']),
        group: _asString(json['group']),
        kind: _asString(json['kind']),
        clearable: _asBool(json['clearable']),
        includeInClearAll: _asBool(json['includeInClearAll']),
        bytes: _asInt(json['bytes']),
        files: _asInt(json['files']),
      );
}

/// 存储分类占用汇总。
class StorageReportInfo {
  const StorageReportInfo({
    required this.categories,
    required this.totalBytes,
    required this.clearableBytes,
  });

  final List<StorageCategoryInfo> categories;
  final int totalBytes;
  final int clearableBytes;

  StorageCategoryInfo? categoryById(String id) {
    for (final item in categories) {
      if (item.id == id) return item;
    }
    return null;
  }

  Map<String, List<StorageCategoryInfo>> grouped() {
    final result = <String, List<StorageCategoryInfo>>{};
    for (final item in categories) {
      (result[item.group] ??= <StorageCategoryInfo>[]).add(item);
    }
    return result;
  }

  factory StorageReportInfo.fromJson(Map<String, dynamic> json) {
    final rawList = json['categories'];
    final list = <StorageCategoryInfo>[];
    if (rawList is List) {
      for (final item in rawList) {
        if (item is Map) {
          list.add(StorageCategoryInfo.fromJson(Map<String, dynamic>.from(item)));
        }
      }
    }
    return StorageReportInfo(
      categories: List.unmodifiable(list),
      totalBytes: _asInt(json['totalBytes']),
      clearableBytes: _asInt(json['clearableBytes']),
    );
  }
}

/// 单分类清理结果。
class StorageClearResultInfo {
  const StorageClearResultInfo({
    required this.id,
    required this.ok,
    required this.error,
    required this.freedBytes,
    required this.deletedFiles,
    required this.failedFiles,
  });

  final String id;
  final bool ok;
  final String? error;
  final int freedBytes;
  final int deletedFiles;
  final int failedFiles;

  factory StorageClearResultInfo.fromJson(Map<String, dynamic> json) =>
      StorageClearResultInfo(
        id: _asString(json['id']),
        ok: _asBool(json['ok']),
        error: _asNullableString(json['error']),
        freedBytes: _asInt(json['freedBytes']),
        deletedFiles: _asInt(json['deletedFiles']),
        failedFiles: _asInt(json['failedFiles']),
      );
}

/// 一键清理结果汇总。
class StorageClearAllInfo {
  const StorageClearAllInfo({
    required this.items,
    required this.freedBytes,
    required this.deletedFiles,
    required this.failedFiles,
  });

  final List<StorageClearResultInfo> items;
  final int freedBytes;
  final int deletedFiles;
  final int failedFiles;

  bool get allOk => failedFiles == 0 && items.every((item) => item.ok);

  factory StorageClearAllInfo.fromJson(Map<String, dynamic> json) {
    final rawList = json['items'];
    final list = <StorageClearResultInfo>[];
    if (rawList is List) {
      for (final item in rawList) {
        if (item is Map) {
          list.add(
            StorageClearResultInfo.fromJson(Map<String, dynamic>.from(item)),
          );
        }
      }
    }
    return StorageClearAllInfo(
      items: List.unmodifiable(list),
      freedBytes: _asInt(json['freedBytes']),
      deletedFiles: _asInt(json['deletedFiles']),
      failedFiles: _asInt(json['failedFiles']),
    );
  }
}

/// 曲库数据库 VACUUM 结果。
class StorageVacuumInfo {
  const StorageVacuumInfo({
    required this.beforeBytes,
    required this.afterBytes,
    required this.savedBytes,
  });

  final int beforeBytes;
  final int afterBytes;
  final int savedBytes;

  factory StorageVacuumInfo.fromJson(Map<String, dynamic> json) =>
      StorageVacuumInfo(
        beforeBytes: _asInt(json['beforeBytes']),
        afterBytes: _asInt(json['afterBytes']),
        savedBytes: _asInt(json['savedBytes']),
      );
}

String _asString(Object? value) => value is String ? value : '';

String? _asNullableString(Object? value) => value is String ? value : null;

int _asInt(Object? value) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  return int.tryParse(value?.toString() ?? '') ?? 0;
}

bool _asBool(Object? value) => value == true || value == 'true';

/// 统一容量格式化（B / KB / MB / GB，1024 进制，保留 1 位小数）。
String formatStorageBytes(int bytes) {
  if (bytes <= 0) return '0 B';
  const units = <String>['B', 'KB', 'MB', 'GB', 'TB'];
  var value = bytes.toDouble();
  var unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  if (unit == 0) return '$bytes B';
  return '${value.toStringAsFixed(1)} ${units[unit]}';
}
