import 'dart:async';

import 'package:shared_preferences/shared_preferences.dart';

import 'client_hooks.dart';
import 'fallback_modules_registry.dart';

const fallbackSyncInterval = Duration(minutes: 30);
var _fallbackSyncing = false;

/// 归一化服务端返回 { config, signature, keyId? }，字段缺失返回 null。
(String, String, String?)? normalizeServerFallbackConfig(Object? raw) {
  if (raw is! Map) return null;
  final configJson = raw['config']?.toString() ?? '';
  final signature = raw['signature']?.toString().toLowerCase() ?? '';
  if (configJson.isEmpty || signature.isEmpty) return null;
  final keyId = raw['keyId']?.toString();
  return (
    configJson,
    signature,
    (keyId == null || keyId.isEmpty) ? null : keyId,
  );
}

/// 通用同步执行器：各端只负责提供 fetchFallbackModules 回调。
Future<bool> syncFallbackModulesFrom(
  Future<Object?> Function() fetchFallbackModules,
) async {
  if (_fallbackSyncing) return false;
  _fallbackSyncing = true;
  try {
    final data = await fetchFallbackModules();
    final normalized = normalizeServerFallbackConfig(data);
    if (normalized == null) return true;
    await applyServerFallbackConfig(
      normalized.$1,
      normalized.$2,
      keyId: normalized.$3,
    );
    return true;
  } catch (e) {
    sharedLogWarn('plugin', '[FallbackConfig] 拉取服务端配置失败（保留本地缓存）: $e');
    return false;
  } finally {
    _fallbackSyncing = false;
  }
}

/// 清理旧版 v1 兜底模块缓存。
Future<void> cleanupLegacyFallbackModuleCache() async {
  try {
    final prefs = await SharedPreferences.getInstance();
    const legacyKey = 'xianyu_fallback_modules_v1';
    if (prefs.containsKey(legacyKey)) {
      await prefs.remove(legacyKey);
      sharedLogInfo('plugin', '[FallbackConfig] 已清理旧版模块缓存');
    }
  } catch (e) {
    sharedLogWarn('plugin', '清理旧版模块缓存失败: $e');
  }
}
