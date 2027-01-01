/// Sync V3 跨端协议模型与纯逻辑（纯 Dart：不依赖 Flutter / FRB / Riverpod / IO）。
/// 服务端实现见 `XianYu-Music-Server/server/src/sync_v3.rs`。
library;

class SyncV3Domain {
  static const favorites = 'favorites';
  static const playlists = 'playlists';
  static const playlistSongs = 'playlist_songs';
  static const plugins = 'plugins';
  static const subscriptions = 'subscriptions';
  static const settings = 'settings';
  static const history = 'history';
  static const cloudCreds = 'cloud_creds';

  static const all = <String>[
    favorites,
    playlists,
    playlistSongs,
    plugins,
    subscriptions,
    settings,
    history,
    cloudCreds,
  ];

  static bool isKnown(String domain) => all.contains(domain);
}

/// 服务端 pull 返回的单条记录。
class SyncV3Record {
  final String domain;
  final String recordId;
  final int seq;
  final int rev;
  final bool deleted;
  final Object? payload;

  const SyncV3Record({
    required this.domain,
    required this.recordId,
    required this.seq,
    required this.rev,
    required this.deleted,
    required this.payload,
  });

  static SyncV3Record? tryParse(Object? raw) {
    if (raw is! Map) return null;
    final domain = raw['domain'];
    final id = raw['record_id'];
    final seq = raw['seq'];
    final rev = raw['rev'];
    if (domain is! String || !SyncV3Domain.isKnown(domain)) return null;
    if (id is! String || id.isEmpty) return null;
    if (seq is! num || rev is! num) return null;
    return SyncV3Record(
      domain: domain,
      recordId: id,
      seq: seq.toInt(),
      rev: rev.toInt(),
      deleted: raw['deleted'] == true,
      payload: raw['payload'],
    );
  }
}

/// 单条待提交变更（outbox 项）。
class SyncV3Mutation {
  final String mutationId;
  final String domain;
  final String recordId;
  final String op; // upsert | delete
  final int baseRev;
  final Object? payload;
  final int createdAtMs;

  const SyncV3Mutation({
    required this.mutationId,
    required this.domain,
    required this.recordId,
    required this.op,
    required this.baseRev,
    this.payload,
    this.createdAtMs = 0,
  });

  bool get isValid =>
      mutationId.isNotEmpty &&
      mutationId.length <= 64 &&
      SyncV3Domain.isKnown(domain) &&
      recordId.isNotEmpty &&
      recordId.length <= 191 &&
      (op == 'upsert' || op == 'delete') &&
      baseRev >= 0;

  Map<String, Object?> toWire() => <String, Object?>{
    'mutation_id': mutationId,
    'domain': domain,
    'id': recordId,
    'op': op,
    'base_rev': baseRev,
    if (op == 'upsert') 'payload': payload,
  };

  Map<String, Object?> toJson() => <String, Object?>{
    ...toWire(),
    'created_ms': createdAtMs,
  };

  static SyncV3Mutation? tryFromJson(Object? raw) {
    if (raw is! Map) return null;
    final m = SyncV3Mutation(
      mutationId: raw['mutation_id'] is String ? raw['mutation_id'] as String : '',
      domain: raw['domain'] is String ? raw['domain'] as String : '',
      recordId: raw['id'] is String ? raw['id'] as String : '',
      op: raw['op'] is String ? raw['op'] as String : '',
      baseRev: raw['base_rev'] is num ? (raw['base_rev'] as num).toInt() : -1,
      payload: raw['payload'],
      createdAtMs: raw['created_ms'] is num ? (raw['created_ms'] as num).toInt() : 0,
    );
    return m.isValid ? m : null;
  }
}

/// 服务端 push 返回的一条结果。
class SyncV3PushResult {
  final String mutationId;
  final String status; // applied | conflict | invalid
  final int? rev;
  final int? seq;
  final bool idempotentReplay;
  final SyncV3Record? current;

  const SyncV3PushResult({
    required this.mutationId,
    required this.status,
    this.rev,
    this.seq,
    this.idempotentReplay = false,
    this.current,
  });

  bool get applied => status == 'applied';
  bool get conflict => status == 'conflict';

  static SyncV3PushResult? tryParse(Object? raw) {
    if (raw is! Map) return null;
    final mid = raw['mutation_id'];
    final status = raw['status'];
    if (mid is! String || status is! String) return null;
    SyncV3Record? cur;
    final c = raw['current'];
    if (c is Map) {
      cur = SyncV3Record(
        domain: '',
        recordId: '',
        seq: 0,
        rev: c['rev'] is num ? (c['rev'] as num).toInt() : 0,
        deleted: c['deleted'] == true,
        payload: c['payload'],
      );
    }
    return SyncV3PushResult(
      mutationId: mid,
      status: status,
      rev: raw['rev'] is num ? (raw['rev'] as num).toInt() : null,
      seq: raw['seq'] is num ? (raw['seq'] as num).toInt() : null,
      idempotentReplay: raw['idempotent_replay'] == true,
      current: cur,
    );
  }
}

/// 冲突解决策略：对于可合并的设置分节/歌单元数据按 HLC（本地时间 ms + 设备 ID 字典序）
/// 比较，取较新值；同等 HLC 保留服务端值避免抖动。删除项以服务端 rev 为准。
class SyncV3Hlc {
  final int ms;
  final String deviceId;
  const SyncV3Hlc(this.ms, this.deviceId);

  /// 返回 true 表示 local 胜出；false 表示应采纳 remote。
  static bool localWins(SyncV3Hlc local, SyncV3Hlc remote) {
    if (local.ms != remote.ms) return local.ms > remote.ms;
    return local.deviceId.compareTo(remote.deviceId) > 0;
  }
}

/// outbox 内存队列：纯逻辑，持久化由宿主（SQLite/SharedPreferences）负责。
class SyncV3Outbox {
  final List<SyncV3Mutation> _items = <SyncV3Mutation>[];

  List<SyncV3Mutation> get items => List<SyncV3Mutation>.unmodifiable(_items);
  bool get isEmpty => _items.isEmpty;
  int get length => _items.length;

  bool enqueue(SyncV3Mutation m) {
    if (!m.isValid) return false;
    if (_items.any((e) => e.mutationId == m.mutationId)) return false;
    _items.add(m);
    return true;
  }

  /// 取最多 [limit] 条待提交项（不改顺序）。
  List<SyncV3Mutation> takeBatch(int limit) {
    if (limit <= 0 || _items.isEmpty) return const <SyncV3Mutation>[];
    return _items.take(limit).toList(growable: false);
  }

  /// 已 applied（或幂等重放已应用）的项移除 outbox。
  void acknowledge(Iterable<SyncV3PushResult> results) {
    final done = <String>{
      for (final r in results)
        if (r.status == 'applied') r.mutationId,
    };
    _items.removeWhere((m) => done.contains(m.mutationId));
  }

  /// 遇到冲突：用服务端 current.rev 作为新 base_rev 更新 outbox 项重试。
  void rebaseConflict(String mutationId, int serverRev) {
    for (var i = 0; i < _items.length; i++) {
      final m = _items[i];
      if (m.mutationId == mutationId) {
        _items[i] = SyncV3Mutation(
          mutationId: m.mutationId,
          domain: m.domain,
          recordId: m.recordId,
          op: m.op,
          baseRev: serverRev,
          payload: m.payload,
          createdAtMs: m.createdAtMs,
        );
        return;
      }
    }
  }

  /// 持久化往返用。
  List<Object?> toJson() => _items.map((m) => m.toJson()).toList();
  static SyncV3Outbox fromJson(Object? raw) {
    final box = SyncV3Outbox();
    if (raw is List) {
      for (final e in raw) {
        final m = SyncV3Mutation.tryFromJson(e);
        if (m != null) box.enqueue(m);
      }
    }
    return box;
  }
}
