import 'dart:async' show Future, unawaited;
import 'dart:convert' show jsonEncode;

import 'package:flutter/foundation.dart' show ValueNotifier;

import 'client_hooks.dart';
import 's2t_table.dart';

enum I18nMode { zhCn, zhTw, en }

/// Core 简繁转换桥（同步 FRB 调用的最小签名）；字表 JSON 由引擎缓存并传入。
typedef I18nS2tConvertFn =
    String? Function({
      required String text,
      required String wordMapJson,
      required String charMapJson,
    });

/// Mobile / Watch 共享 i18n 引擎：词典由各端注入（Watch 多一份手表词表），
/// 模式、缓存、简繁转换、占位符替换与 Core 优先/本地兜底策略集中在此。
/// 各端仅保留薄包装与端专属能力（Watch 的 localizeMessage/I18nScope 等）。
class I18nEngine {
  I18nEngine({
    required Map<String, String> enDict,
    required Map<String, String> twDict,
    I18nS2tConvertFn? coreConvert,
    this.deferModeNotify = false,
  }) : enDict = enDict,
       twDict = twDict,
       _coreConvert = coreConvert;

  final Map<String, String> enDict;
  final Map<String, String> twDict;

  /// 是否把 modeVersion 通知延后到微任务（Watch 在 build 中切语言，
  /// 同步 notify 会触发依赖方在 build 期间 markNeedsBuild）。
  final bool deferModeNotify;

  I18nS2tConvertFn? _coreConvert;

  I18nMode _mode = I18nMode.zhCn;
  I18nMode get mode => _mode;

  final ValueNotifier<int> modeVersion = ValueNotifier(0);

  final Map<String, String> _convCache = {};
  static const int _maxCacheEntries = 4096;

  bool _coreConvertFailed = false;
  ({String s2tWords, String s2tChars, String twWords, String twChars})?
  _s2tTableJson;
  int? _maxS2tPhraseLen;
  int? _maxTwPhraseLen;

  void setMode(I18nMode m) {
    if (m == _mode) return;
    _mode = m;
    _convCache.clear();
    if (deferModeNotify) {
      final next = modeVersion.value + 1;
      unawaited(
        Future<void>.microtask(() {
          if (modeVersion.value < next) modeVersion.value = next;
        }),
      );
    } else {
      modeVersion.value++;
    }
  }

  /// 直接改模式（测试常用），与 setMode 等价。
  set mode(I18nMode m) => setMode(m);

  String tr(String source, [Map<String, Object>? args]) {
    if (source.isEmpty) return source;
    String out;
    switch (_mode) {
      case I18nMode.zhCn:
        out = source;
      case I18nMode.zhTw:
        out = twDict[source] ?? _toTraditional(source);
      case I18nMode.en:
        out = enDict[source] ?? source;
    }
    if (args != null && args.isNotEmpty) {
      out = out.replaceAllMapped(
        _placeholderRe,
        (m) => '${args[m.group(1)] ?? m.group(0)}',
      );
    }
    return out;
  }

  String localizeLyricText(String text) =>
      _mode == I18nMode.zhTw ? _convertS2t(text) : text;

  static final RegExp _placeholderRe = RegExp(r'\{([a-zA-Z][a-zA-Z0-9]*)\}');
  static final RegExp _hanRe = RegExp(r'[\u3400-\u9fff\uf900-\ufaff]');

  bool _containsHan(String s) => _hanRe.hasMatch(s);

  String _toTraditional(String text) {
    if (text.length > 64) return _convertS2t(text);
    final cached = _convCache[text];
    if (cached != null) return cached;
    final converted = _convertS2t(text);
    if (_convCache.length >= _maxCacheEntries) {
      _convCache.clear();
    }
    _convCache[text] = converted;
    return converted;
  }

  String _convertS2t(String text) {
    if (!_containsHan(text)) return text;
    // Core 优先（s2t::s2t_convert 两阶段，字表照传、缓存留在调用层）；
    // 桥异常/未加载回退 Dart 原实现，并停试避免每次重复抛错。
    final convert = _coreConvert;
    if (convert != null && !_coreConvertFailed) {
      try {
        final t = _s2tTableJson ??= (
          s2tWords: jsonEncode(s2tPhrases),
          s2tChars: jsonEncode(s2tChars),
          twWords: jsonEncode(twPhrases),
          twChars: jsonEncode(twVariantChars),
        );
        final stage1 = convert(
          text: text,
          wordMapJson: t.s2tWords,
          charMapJson: t.s2tChars,
        );
        if (stage1 != null) {
          final out = convert(
            text: stage1,
            wordMapJson: t.twWords,
            charMapJson: t.twChars,
          );
          // 兜底 returning stage1（与 Mobile 原实现一致）
          return out ?? stage1;
        }
      } catch (e) {
        sharedLogDebug('i18n', 'i18n convert fallback: $e');
      }
      _coreConvertFailed = true;
    }
    _maxS2tPhraseLen ??= _maxKeyLen(s2tPhrases);
    final stage1 = _mapSegments(text, s2tPhrases, _maxS2tPhraseLen!, s2tChars);
    _maxTwPhraseLen ??= _maxKeyLen(twPhrases);
    return _mapSegments(stage1, twPhrases, _maxTwPhraseLen!, twVariantChars);
  }

  int _maxKeyLen(Map<String, String> m) {
    var len = 0;
    for (final k in m.keys) {
      if (k.length > len) len = k.length;
    }
    return len;
  }

  String _mapSegments(
    String text,
    Map<String, String> phrases,
    int maxPhraseLen,
    Map<String, String> chars,
  ) {
    if (phrases.isEmpty && chars.isEmpty) return text;
    final buf = StringBuffer();
    final runes = text.runes.toList();
    var i = 0;
    while (i < runes.length) {
      final ch = String.fromCharCode(runes[i]);
      if (!_hanRe.hasMatch(ch)) {
        buf.write(ch);
        i++;
        continue;
      }
      var matched = false;
      final remain = runes.length - i;
      final tryLen = remain < maxPhraseLen ? remain : maxPhraseLen;
      for (var l = tryLen; l >= 2; l--) {
        final seg = String.fromCharCodes(runes, i, i + l);
        final hit = phrases[seg];
        if (hit != null) {
          buf.write(hit);
          i += l;
          matched = true;
          break;
        }
      }
      if (!matched) {
        final one = String.fromCharCode(runes[i]);
        buf.write(chars[one] ?? one);
        i++;
      }
    }
    return buf.toString();
  }
}
