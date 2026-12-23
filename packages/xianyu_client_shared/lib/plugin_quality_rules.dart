/// 插件音质档位规则 fallback 常量与纯函数（Core music/quality 不可用时使用）。
/// 运行时各端优先经 FRB 取 Core 缓存；此文件只保留与 Core 对齐的兜底数据与
/// 纯算法，避免 Mobile/Watch 两份拷贝漂移。

const List<String> pluginQualityLadderFallback = [
  'mgg',
  '128k',
  '192k',
  '320k',
  'flac',
  'flac24bit',
  'hires',
  'vinyl',
  'dolby',
  'dts',
  'atmos',
  'atmos_plus',
  'atmos_pro',
  'master',
];

const Map<String, String> pluginQualityAliasesFallback = {
  '96k': 'mgg',
  'ogg96': 'mgg',
  'mgg': 'mgg',
  '128': '128k',
  '128k': '128k',
  '192': '192k',
  '192k': '192k',
  'ogg192': '192k',
  '320': '320k',
  '320k': '320k',
  'ogg320': '320k',
  'exhigh': '320k',
  'flac': 'flac',
  'sq': 'flac',
  'super': 'flac',
  'lossless': 'flac',
  'flac24': 'flac24bit',
  '24bit': 'flac24bit',
  '24bits': 'flac24bit',
  '24_bit': 'flac24bit',
  'flac24bit': 'flac24bit',
  'hires': 'hires',
  'hi-res': 'hires',
  'hi_res': 'hires',
  'hr': 'hires',
  'vinyl': 'vinyl',
  'dolby': 'dolby',
  'dts': 'dts',
  'atmos': 'atmos',
  'galaxy': 'atmos',
  'atmosplus': 'atmos_plus',
  'atmos_plus': 'atmos_plus',
  'atmos+': 'atmos_plus',
  'galaxy51': 'atmos_plus',
  'atmospro': 'atmos_pro',
  'atmos_pro': 'atmos_pro',
  'galaxy916': 'atmos_pro',
  'master': 'master',
};

const Map<String, String> pluginQualityBakaLegacyFallback = {
  'mgg': 'low',
  '128k': 'low',
  '192k': 'standard',
  '320k': 'high',
  'flac': 'super',
  'flac24bit': 'super',
  'hires': 'super',
  'vinyl': 'super',
  'dolby': 'super',
  'dts': 'super',
  'atmos': 'super',
  'atmos_plus': 'super',
  'atmos_pro': 'super',
  'master': 'super',
};

const List<String> pluginMfQualityOrder = ['low', 'standard', 'high', 'super'];

String? pluginNormalizeQualityKeyFallback(
  dynamic raw, {
  List<String> ladder = pluginQualityLadderFallback,
  Map<String, String> aliases = pluginQualityAliasesFallback,
}) {
  if (raw is! String) return null;
  final normalized = raw
      .trim()
      .toLowerCase()
      .replaceAll(RegExp(r'\s+'), '')
      .replaceAll('-', '_');
  if (normalized.isEmpty) return null;
  return ladder.contains(normalized) ? normalized : aliases[normalized];
}

String pluginQualityKeyToPluginString(String q) => q == 'mgg' ? '96k' : q;

bool pluginIsLosslessFallback(
  String q, {
  List<String> ladder = pluginQualityLadderFallback,
}) => ladder.indexOf(q) >= ladder.indexOf('flac');

String pluginQualityKeyToMfQualityFallback(
  String q, {
  List<String> ladder = pluginQualityLadderFallback,
}) {
  final rank = ladder.indexOf(q);
  if (rank < 0) return 'standard';
  if (rank >= 5) return 'super';
  if (rank >= 4) return 'high';
  if (rank >= 3) return 'standard';
  return 'low';
}

List<String> pluginMusicFreeQualityCandidatesFallback(
  String preferred,
  String fallback, {
  List<String> ladder = pluginQualityLadderFallback,
}) {
  final baseMf = pluginQualityKeyToMfQualityFallback(preferred, ladder: ladder);
  if (fallback == 'pause') return [baseMf];
  final baseIdx = pluginMfQualityOrder.indexOf(baseMf);
  final order = <String>[baseMf];
  for (var i = baseIdx + 1; i < pluginMfQualityOrder.length; i++) {
    order.add(pluginMfQualityOrder[i]);
  }
  for (var i = baseIdx - 1; i >= 0; i--) {
    order.add(pluginMfQualityOrder[i]);
  }
  return order;
}

List<String> pluginMusicFreeNativeCandidatesDartFallback(
  String preferred,
  String fallback,
  Set<String> declaredKeys, {
  List<String> ladder = pluginQualityLadderFallback,
  Map<String, String> aliases = pluginQualityAliasesFallback,
}) {
  final ladderDesc = ladder.reversed.toList();
  final candidates = <String>[];
  final seen = <String>{};
  void add(String qk) {
    final pluginQ = pluginQualityKeyToPluginString(qk);
    if (seen.add(pluginQ)) candidates.add(pluginQ);
    if (pluginIsLosslessFallback(qk, ladder: ladder) && seen.add('super')) {
      candidates.add('super');
    }
  }

  if (fallback == 'pause') {
    add(preferred);
  } else if (fallback == 'higher') {
    final start = ladder.indexOf(preferred);
    if (start >= 0) {
      for (var i = start; i < ladder.length; i++) {
        add(ladder[i]);
      }
    } else {
      add(preferred);
    }
  } else {
    final start = ladderDesc.indexOf(preferred);
    if (start >= 0) {
      for (var i = start; i < ladderDesc.length; i++) {
        add(ladderDesc[i]);
      }
    } else {
      add(preferred);
    }
  }

  if (declaredKeys.isNotEmpty) {
    final filtered = candidates.where((c) {
      final norm = pluginNormalizeQualityKeyFallback(
        c,
        ladder: ladder,
        aliases: aliases,
      );
      return norm != null && declaredKeys.contains(norm);
    }).toList();
    if (filtered.isNotEmpty) return filtered;
  }
  return candidates.take(1).toList();
}

List<String> pluginBakaQualityCandidatesFallback(
  String preferred,
  String fallback,
  Set<String> declaredKeys, {
  List<String> ladder = pluginQualityLadderFallback,
}) {
  final ladderDesc = ladder.reversed.toList();
  final native = <String>[];
  final seen = <String>{};
  void add(String qk) {
    if (seen.add(qk)) native.add(qk);
  }

  if (fallback == 'pause') {
    add(preferred);
  } else if (fallback == 'higher') {
    final start = ladder.indexOf(preferred);
    if (start >= 0) {
      for (var i = start; i < ladder.length; i++) {
        add(ladder[i]);
      }
    } else {
      add(preferred);
    }
  } else {
    final start = ladderDesc.indexOf(preferred);
    if (start >= 0) {
      for (var i = start; i < ladderDesc.length; i++) {
        add(ladderDesc[i]);
      }
    } else {
      add(preferred);
    }
  }

  if (declaredKeys.isNotEmpty) {
    final filtered = native.where(declaredKeys.contains).toList();
    if (filtered.isNotEmpty) {
      native
        ..clear()
        ..addAll(filtered);
    }
  } else {
    final idx = ladder.indexOf(preferred);
    if (idx >= 0) {
      final adj = fallback == 'higher'
          ? (idx + 1 < ladder.length ? ladder[idx + 1] : null)
          : (idx - 1 >= 0 ? ladder[idx - 1] : null);
      if (adj != null) add(adj);
    }
  }
  return native;
}
