import 'package:flutter/foundation.dart' show debugPrint;

/// 共享 Dart 包与各端之间的最小运行时钩子：避免共享包反向依赖客户端
/// 的 i18n / 日志实现，同时保持各端原有行为（绑定后完全委托给本端实现）。

typedef SharedTranslateFn =
    String Function(String source, [Map<String, Object>? args]);
typedef SharedLogFn = void Function(String category, String message);

SharedTranslateFn _translateHook = (source, [args]) => source;
SharedLogFn _debugHook = _defaultLog;
SharedLogFn _infoHook = _defaultLog;
SharedLogFn _warnHook = _defaultLog;
SharedLogFn _errorHook = _defaultLog;

void _defaultLog(String category, String message) =>
    debugPrint('[$category] $message');

String sharedTr(String source, [Map<String, Object>? args]) =>
    _translateHook(source, args);

void sharedLogDebug(String category, String message) =>
    _debugHook(category, message);
void sharedLogInfo(String category, String message) =>
    _infoHook(category, message);
void sharedLogWarn(String category, String message) =>
    _warnHook(category, message);
void sharedLogError(String category, String message) =>
    _errorHook(category, message);

/// 各端启动时绑定本端 i18n / AppLog 实现；未绑定时保持安全默认值。
void bindSharedClientHooks({
  SharedTranslateFn? translate,
  SharedLogFn? debug,
  SharedLogFn? info,
  SharedLogFn? warn,
  SharedLogFn? error,
}) {
  if (translate != null) _translateHook = translate;
  if (debug != null) _debugHook = debug;
  if (info != null) _infoHook = info;
  if (warn != null) _warnHook = warn;
  if (error != null) _errorHook = error;
}
