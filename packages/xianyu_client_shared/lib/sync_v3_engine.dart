/// Sync V3 通用客户端同步引擎（纯 Dart）。
/// 负责：manifest 差异判断、outbox 批量推送、冲突返回、按域 cursor 增量拉取与状态序列化。
/// 本地存储/网络/UI 全部由宿主通过回调与 [SyncV3RequestAction] 注入，不依赖 Flutter/IO。
library;

import 'sync_v3.dart';

/// 宿主提供的请求函数（Mobile/Watch 可用 AuthNotifier.requestAction，桌面可用签名请求）。
typedef SyncV3RequestAction =
    Future<Map<String, Object?>?> Function(
      String action,
      Map<String, Object?> body,
    );

class SyncV3SyncOutcome {
  final List<SyncV3Record> pulledRecords;
  final List<SyncV3PushResult> pushResults;
  final List<SyncV3PushResult> conflicts;
  final bool manifestUnchanged;
  final int pushBatches;
  final int pullPages;

  const SyncV3SyncOutcome({
    this.pulledRecords = const <SyncV3Record>[],
    this.pushResults = const <SyncV3PushResult>[],
    this.conflicts = const <SyncV3PushResult>[],
    this.manifestUnchanged = false,
    this.pushBatches = 0,
    this.pullPages = 0,
  });
}

/// 可持久化的客户端同步状态（建议存本地 SQLite/SharedPreferences JSON）。
class SyncV3LocalState {
  final Map<String, int> cursors;
  final Map<String, int> recordRevs;
  final SyncV3Outbox outbox;

  SyncV3LocalState({
    Map<String, int>? cursors,
    Map<String, int>? recordRevs,
    SyncV3Outbox? outbox,
  }) : cursors = cursors ?? <String, int>{},
       recordRevs = recordRevs ?? <String, int>{},
       outbox = outbox ?? SyncV3Outbox();

  static String revKey(String domain, String recordId) => '$domain\u001f$recordId';

  int revOf(String domain, String recordId) =>
      recordRevs[revKey(domain, recordId)] ?? 0;

  void setRev(String domain, String recordId, int rev) {
    recordRevs[revKey(domain, recordId)] = rev;
  }

  Map<String, Object?> toJson() => <String, Object?>{
    'cursors': cursors,
    'record_revs': recordRevs,
    'outbox': outbox.toJson(),
  };

  static SyncV3LocalState fromJson(Object? raw) {
    if (raw is! Map) return SyncV3LocalState();
    final cursors = <String, int>{};
    final curRaw = raw['cursors'];
    if (curRaw is Map) {
      curRaw.forEach((k, v) {
        if (k is String && v is num) cursors[k] = v.toInt();
      });
    }
    final revs = <String, int>{};
    final revRaw = raw['record_revs'];
    if (revRaw is Map) {
      revRaw.forEach((k, v) {
        if (k is String && v is num) revs[k] = v.toInt();
      });
    }
    return SyncV3LocalState(
      cursors: cursors,
      recordRevs: revs,
      outbox: SyncV3Outbox.fromJson(raw['outbox']),
    );
  }
}

/// 通用引擎：宿主只需实现请求回调，并把拉到的 records 应用到本地业务库。
class SyncV3Engine {
  final SyncV3RequestAction request;
  final SyncV3LocalState state;

  SyncV3Engine({required this.request, required this.state});

  /// 本地产生一条变更时调用：把 mutation 入 outbox（payload 由业务层构造）。
  SyncV3Mutation? stageMutation({
    required String mutationId,
    required String domain,
    required String recordId,
    required String op,
    Object? payload,
    int? baseRev,
  }) {
    final m = SyncV3Mutation(
      mutationId: mutationId,
      domain: domain,
      recordId: recordId,
      op: op,
      baseRev: baseRev ?? state.revOf(domain, recordId),
      payload: payload,
      createdAtMs: DateTime.now().millisecondsSinceEpoch,
    );
    return state.outbox.enqueue(m) ? m : null;
  }

  /// 一次完整往返：先推送 outbox 中一批（处理冲突），再按 manifest/cursor 拉取增量。
  /// [onApplyRecords] 在拿到新记录后调用，宿主在此写入本地业务库并更新自己的索引。
  Future<SyncV3SyncOutcome> syncOnce({
    required String userId,
    required String deviceId,
    Future<void> Function(List<SyncV3Record> records)? onApplyRecords,
    int maxPushBatches = 3,
    int pushBatchSize = 50,
    int pullLimit = 198,
    bool useManifest = true,
  }) async {
    final results = <SyncV3PushResult>[];
    final conflicts = <SyncV3PushResult>[];
    var pushBatches = 0;

    // 1) 推送 outbox 直到为空或无进展/达批次上限
    for (var b = 0; b < maxPushBatches; b++) {
      final batch = state.outbox.takeBatch(pushBatchSize);
      if (batch.isEmpty) break;
      final resp = await request('sync_v3_push', <String, Object?>{
        'user_id': userId,
        'device_id': deviceId,
        'mutations': batch.map((m) => m.toWire()).toList(),
      });
      final rawResults = resp?['results'];
      if (rawResults is! List) break;
      pushBatches++;
      final parsed = <SyncV3PushResult>[];
      for (final raw in rawResults) {
        final r = SyncV3PushResult.tryParse(raw);
        if (r == null) continue;
        parsed.add(r);
        results.add(r);
        if (r.status == 'applied') {
          for (final m in batch) {
            if (m.mutationId == r.mutationId && r.rev != null) {
              state.setRev(m.domain, m.recordId, r.rev!);
              break;
            }
          }
        } else if (r.status == 'conflict') {
          conflicts.add(r);
          final serverRev = r.current?.rev;
          if (serverRev != null) state.outbox.rebaseConflict(r.mutationId, serverRev);
        }
      }
      state.outbox.acknowledge(parsed);
      if (parsed.any((r) => r.conflict)) break; // 冲突需宿主合并 payload 后再下一轮
    }

    // 2) manifest 判断是否需要拉取
    if (useManifest) {
      final manifest = await request('sync_v3_manifest', <String, Object?>{
        'user_id': userId,
      });
      final domains = manifest?['domains'];
      if (domains is Map) {
        var anyNew = false;
        domains.forEach((domain, info) {
          if (domain is! String || info is! Map) return;
          final serverSeq = info['seq'] is num ? (info['seq'] as num).toInt() : 0;
          final localSeq = state.cursors[domain] ?? 0;
          if (serverSeq > localSeq) anyNew = true;
        });
        if (!anyNew) {
          return SyncV3SyncOutcome(
            pulledRecords: const <SyncV3Record>[],
            pushResults: results,
            conflicts: conflicts,
            manifestUnchanged: true,
            pushBatches: pushBatches,
          );
        }
      }
    }

    // 3) 按 cursor 分页拉取增量
    final pulled = <SyncV3Record>[];
    var pullPages = 0;
    for (var page = 0; page < 50; page++) {
      final resp = await request('sync_v3_pull', <String, Object?>{
        'user_id': userId,
        'cursors': Map<String, Object?>.from(state.cursors),
        'limit': pullLimit,
      });
      final rawRecords = resp?['records'];
      final next = resp?['next_cursors'];
      if (rawRecords is List) {
        final pageRecords = <SyncV3Record>[];
        for (final raw in rawRecords) {
          final rec = SyncV3Record.tryParse(raw);
          if (rec != null) {
            pageRecords.add(rec);
            pulled.add(rec);
          }
        }
        if (pageRecords.isNotEmpty && onApplyRecords != null) {
          await onApplyRecords(pageRecords);
        }
        for (final rec in pageRecords) {
          if (rec.seq > (state.cursors[rec.domain] ?? 0)) {
            state.cursors[rec.domain] = rec.seq;
          }
          state.setRev(rec.domain, rec.recordId, rec.rev);
        }
      }
      if (next is Map) {
        next.forEach((k, v) {
          if (k is String && v is num && v.toInt() > (state.cursors[k] ?? 0)) {
            state.cursors[k] = v.toInt();
          }
        });
      }
      pullPages++;
      final hasMore = resp?['has_more'] == true;
      if (!hasMore) break;
    }

    return SyncV3SyncOutcome(
      pulledRecords: pulled,
      pushResults: results,
      conflicts: conflicts,
      manifestUnchanged: false,
      pushBatches: pushBatches,
      pullPages: pullPages,
    );
  }
}
