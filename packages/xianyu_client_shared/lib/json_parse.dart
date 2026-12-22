import 'dart:convert';

/// 统一的 JSON 解码/解析入口。
///
/// 腕上端与 Rust Core、云同步接口之间大量以 JSON 字符串交换数据。直接
/// `jsonDecode(...) as Map<String, dynamic>` 在字段类型异常时只会抛出
/// 难以定位的 `TypeError`；这里集中做形态校验并给出带 [label] 的
/// [FormatException]，同时把 `Map<dynamic, dynamic>` 安全归一化为字符串键。

/// 解码一段 JSON 文本并断言顶层是对象。
Map<String, dynamic> decodeJsonMap(String source, {String label = 'JSON'}) =>
    asJsonMap(jsonDecode(source), label: label);

/// 解码一段 JSON 文本并断言顶层是数组。
List<dynamic> decodeJsonList(String source, {String label = 'JSON'}) =>
    asJsonList(jsonDecode(source), label: label);

/// 将已解码的值断言为 JSON 对象，必要时转换字符串键。
Map<String, dynamic> asJsonMap(Object? value, {String label = 'JSON'}) {
  if (value is Map<String, dynamic>) return value;
  if (value is Map) return Map<String, dynamic>.from(value);
  throw FormatException('$label: JSON object expected');
}

/// 可空版本：非 Map 返回 null，供可选 JSON 字段安全读取。
Map<String, dynamic>? asJsonMapOrNull(Object? value) {
  if (value is Map<String, dynamic>) return value;
  if (value is Map) return Map<String, dynamic>.from(value);
  return null;
}

/// 将已解码的值断言为 JSON 数组。
List<dynamic> asJsonList(Object? value, {String label = 'JSON'}) {
  if (value is List) return value;
  throw FormatException('$label: JSON array expected');
}

/// 安全读取字符串字段；null 返回 [fallback]，其他类型转字符串。
String jsonString(Object? value, {String fallback = ''}) =>
    value == null ? fallback : value.toString();

/// 安全读取整数字段；支持 num 与数字字符串，失败返回 [fallback]。
int jsonInt(Object? value, {int fallback = 0}) {
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value.trim()) ?? fallback;
  return fallback;
}

/// 安全读取浮点字段；支持 num 与数字字符串，失败返回 [fallback]。
double jsonDouble(Object? value, {double fallback = 0}) {
  if (value is num) return value.toDouble();
  if (value is String) return double.tryParse(value.trim()) ?? fallback;
  return fallback;
}

/// 安全读取布尔字段；只有明确的 true / 1 / "true" 视为 true。
bool jsonBool(Object? value, {bool fallback = false}) {
  if (value is bool) return value;
  if (value is num) return value != 0;
  if (value is String) {
    final v = value.trim().toLowerCase();
    if (v == 'true' || v == '1') return true;
    if (v == 'false' || v == '0') return false;
  }
  return fallback;
}

/// 可空数值读取：仅接受 num，其余返回 null。
num? jsonNumOrNull(Object? value) => value is num ? value : null;

/// 非空数值读取：num / 数字字符串，失败返回 fallback。
num jsonNum(Object? value, {num fallback = 0}) {
  if (value is num) return value;
  if (value is String) return num.tryParse(value.trim()) ?? fallback;
  return fallback;
}

/// 可空字符串读取：仅接受 String，其余（含数字）返回 null。
String? jsonStringOrNull(Object? value) => value is String ? value : null;

/// 可空整数读取：仅接受 num / 数字字符串，其余返回 null。
int? jsonIntOrNull(Object? value) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value.trim());
  return null;
}

/// 可空浮点读取：仅接受 num / 数字字符串，其余返回 null。
double? jsonDoubleOrNull(Object? value) {
  if (value is num) return value.toDouble();
  if (value is String) return double.tryParse(value.trim());
  return null;
}

/// 可空布尔读取：仅接受 bool / 0-1，其余返回 null。
bool? jsonBoolOrNull(Object? value) {
  if (value is bool) return value;
  if (value is num) return value != 0;
  if (value is String) {
    final v = value.trim().toLowerCase();
    if (v == 'true' || v == '1') return true;
    if (v == 'false' || v == '0') return false;
  }
  return null;
}

/// 数组读取：非 List 返回 null。
List<dynamic>? jsonListOrNull(Object? value) => value is List ? value : null;

/// 数组读取：非 List 返回空列表。
List<dynamic> jsonList(Object? value) => value is List ? value : const [];

/// 字符串数组读取：丢弃非字符串元素。
List<String> jsonStringList(Object? value) =>
    value is List ? value.whereType<String>().toList() : const <String>[];

/// 对象数组读取：只保留 Map 元素并归一化为字符串键。
List<Map<String, dynamic>> jsonMapList(Object? value) => value is List
    ? value
          .whereType<Map<dynamic, dynamic>>()
          .map(Map<String, dynamic>.from)
          .toList()
    : const <Map<String, dynamic>>[];

/// 可空 JSON 对象读取：非 Map 返回 null，Map 归一化为字符串键。
Map<String, dynamic>? jsonMapOrNull(Object? value) =>
    value is Map ? Map<String, dynamic>.from(value) : null;

/// 非空 JSON 对象读取：非 Map 返回空可变 Map。
Map<String, dynamic> jsonMapFrom(Object? value) =>
    value is Map ? Map<String, dynamic>.from(value) : <String, dynamic>{};

/// 字符串键值对象读取（HTTP headers 等场景）：非 Map 返回 null。
Map<String, String>? jsonStringMapOrNull(Object? value) => value is Map
    ? value.map((k, v) => MapEntry(k.toString(), v.toString()))
    : null;
