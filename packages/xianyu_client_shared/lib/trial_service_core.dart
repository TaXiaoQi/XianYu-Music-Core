import 'dart:convert';
import 'dart:math';

import 'package:crypto/crypto.dart';

import 'secure_store.dart';
import 'trial_state.dart';

/// 30 天全功能试用 + 一次性买断（不分 Pro）的持久化/同步逻辑。
///
/// Mobile / Watch 共用：只把鉴权请求与当前用户身份以回调注入，
/// 各端 `trial_service.dart` 仅保留 Riverpod provider 包装。
typedef TrialRequestAction =
    Future<Map<String, dynamic>> Function(
      String action,
      Map<String, dynamic> body,
      int fetchTimeoutMs,
    );

typedef TrialCurrentIdentity = Future<String?> Function();

int? _asInt(dynamic value) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value.trim());
  return null;
}

class TrialServiceCore {
  TrialServiceCore({
    required this.requestAction,
    required this.currentIdentity,
  });

  final TrialRequestAction requestAction;
  final TrialCurrentIdentity currentIdentity;

  static const _kDeviceId = 'xy_trial_device_id_v1';
  static const _kStartMs = 'xy_trial_start_ms_v1';
  static const _kMaxSeenMs = 'xy_trial_max_seen_ms_v1';
  static const _kUnlocked = 'xy_trial_unlocked_v1';
  static const _kAllPlatform = 'xy_trial_all_platform_v1';

  Future<String> _deviceId() async {
    var id = await SecureStore.read(_kDeviceId);
    if (id != null && id.trim().isNotEmpty) return id.trim();
    final rnd = Random.secure();
    final bytes = List<int>.generate(16, (_) => rnd.nextInt(256));
    id = bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();
    await SecureStore.write(_kDeviceId, id);
    return id;
  }

  Future<int?> _readInt(String key) async {
    final raw = await SecureStore.read(key);
    return raw == null ? null : int.tryParse(raw.trim());
  }

  Future<TrialState> refresh({bool syncServer = true}) async {
    final now = DateTime.now().millisecondsSinceEpoch;
    var start = await _readInt(_kStartMs) ?? 0;
    var maxSeen = await _readInt(_kMaxSeenMs) ?? 0;
    if (start <= 0) start = now;
    if (maxSeen < start) maxSeen = start;
    var effectiveNow = now;

    if (syncServer) {
      try {
        final deviceId = await _deviceId();
        final deviceHash = sha256.convert(utf8.encode(deviceId)).toString();
        final data = await requestAction(
          'trial_status',
          {'device_hash': deviceHash},
          10000,
        );
        final sStart = _asInt(data['trial_start_ms']);
        final sMax = _asInt(data['max_seen_ms']);
        final sTime = _asInt(data['server_time_ms']);
        if (sStart != null && sStart > 0) start = min(start, sStart);
        if (sMax != null && sMax > 0) maxSeen = max(maxSeen, sMax);
        if (sTime != null && sTime > 0) effectiveNow = max(sTime, maxSeen);
      } catch (_) {
        // 离线或未配置服务器：沿用本地状态继续。
      }
    }

    maxSeen = max(maxSeen, effectiveNow);
    await SecureStore.write(_kStartMs, '$start');
    await SecureStore.write(_kMaxSeenMs, '$maxSeen');

    var unlocked = (await SecureStore.read(_kUnlocked)) == '1';
    var allPlatform = (await SecureStore.read(_kAllPlatform)) == '1';
    if (syncServer) {
      final identity = (await currentIdentity() ?? '').trim();
      if (identity.isNotEmpty) {
        try {
          final data = await requestAction(
            'get_my_entitlements',
            {'ciyuanxi_id': identity},
            10000,
          );
          unlocked = data['unlocked'] == true;
          allPlatform = data['all_platform'] == true;
          await SecureStore.write(_kUnlocked, unlocked ? '1' : '0');
          await SecureStore.write(_kAllPlatform, allPlatform ? '1' : '0');
        } catch (_) {
          // 离线保留上次缓存的权益状态。
        }
      }
    }

    return evaluateTrialState(
      trialStartMs: start,
      maxSeenMs: maxSeen,
      nowMs: effectiveNow,
      unlocked: unlocked,
      allPlatform: allPlatform,
    );
  }
}
