/// App 更新提示专用版本比较（字段化版本 + 预发布标签）。
///
/// 注意：与 Core `version::compare_versions`（token 排序）语义刻意不同，
/// 更新提示需要 `1.0.3-beta4 < 1.0.3`、预发布标签按字母/数字段比较；
/// 此处作为 Mobile/Watch 共享 Dart 单点，不再各端复制。

({List<int> fields, String? pre, int preNum}) parseAppVersion(String raw) {
  var s = raw.trim();
  if (s.isEmpty) return (fields: const <int>[], pre: null, preNum: 0);
  if (s[0] == 'v' || s[0] == 'V') s = s.substring(1);
  if (s.isEmpty) return (fields: const <int>[], pre: null, preNum: 0);
  final dash = s.indexOf('-');
  final main = dash >= 0 ? s.substring(0, dash) : s;
  final preStr = dash >= 0 ? s.substring(dash + 1) : null;
  final fields = main.split('.').map((p) => int.tryParse(p) ?? 0).toList();
  var preNum = 0;
  if (preStr != null) {
    final m = RegExp(r'(\d+)').firstMatch(preStr);
    preNum = m != null ? int.tryParse(m.group(1)!) ?? 0 : 0;
  }
  return (fields: fields, pre: preStr, preNum: preNum);
}

/// 字段化版本比较：a > b 返回 1，a < b 返回 -1，相等返回 0。
int compareAppVersions(String a, String b) {
  final sa = a.trim();
  final sb = b.trim();
  if (sa.isEmpty || sb.isEmpty) {
    return sa.isEmpty == sb.isEmpty ? 0 : (sa.isEmpty ? -1 : 1);
  }
  final pa = parseAppVersion(sa);
  final pb = parseAppVersion(sb);
  final len = pa.fields.length > pb.fields.length
      ? pa.fields.length
      : pb.fields.length;
  for (var i = 0; i < len; i++) {
    final av = i < pa.fields.length ? pa.fields[i] : 0;
    final bv = i < pb.fields.length ? pb.fields[i] : 0;
    if (av != bv) return av > bv ? 1 : -1;
  }
  final preA = pa.pre;
  final preB = pb.pre;
  if (preA == null && preB == null) return 0;
  if (preA == null) return 1;
  if (preB == null) return -1;
  final aToken = RegExp(r'^[a-zA-Z]*').firstMatch(preA)?.group(0) ?? '';
  final bToken = RegExp(r'^[a-zA-Z]*').firstMatch(preB)?.group(0) ?? '';
  if (aToken != bToken) return aToken.compareTo(bToken) > 0 ? 1 : -1;
  if (pa.preNum != pb.preNum) return pa.preNum > pb.preNum ? 1 : -1;
  if (preA != preB) return preA.compareTo(preB) > 0 ? 1 : -1;
  return 0;
}
