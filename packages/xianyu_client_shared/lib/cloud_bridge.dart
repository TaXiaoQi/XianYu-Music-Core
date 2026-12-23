import 'dart:async';

/// 共享 Dart 包调用各端 FRB 生成绑定的最小注入层。
/// 生成物（lib/src/rust/api.dart）位于各客户端，共享包不直接 import；
/// 各端 RustLib.init 成功后绑定一次，之后共享实现统一走 Core。

typedef CloudProxyFn = Future<String> Function({required String reqJson});
typedef RsaPkcs1HexFn =
    String Function({
      required String plain,
      required String modulusHex,
      required String exponentHex,
    });
typedef RsaPkcs1B64Fn =
    String Function({
      required String plain,
      required String modulusHex,
      required String exponentHex,
    });
typedef AesEcbPkcs7B64Fn =
    String Function({required String plain, required String key});
typedef ParseSpkiFn = (String, String)? Function({required String b64Key});
typedef FetchPlaylistFn =
    Future<String> Function({required String source, required String rawId});
typedef VerifyFallbackConfigFn =
    Future<String> Function({
      required String configJson,
      required String signature,
      String? keyId,
    });

CloudProxyFn? _cloudProxyHook;
RsaPkcs1HexFn? _rsaPkcs1HexHook;
RsaPkcs1B64Fn? _rsaPkcs1B64Hook;
AesEcbPkcs7B64Fn? _aesEcbPkcs7B64Hook;
ParseSpkiFn? _parseSpkiHook;
FetchPlaylistFn? _fetchPlaylistHook;
VerifyFallbackConfigFn? _verifyFallbackConfigHook;

Future<String> sharedCloudProxy({required String reqJson}) {
  final hook = _cloudProxyHook;
  if (hook == null) {
    throw StateError('Rust cloud bridge is not bound');
  }
  return hook(reqJson: reqJson);
}

String? sharedRsaPkcs1Hex({
  required String plain,
  required String modulusHex,
  required String exponentHex,
}) {
  final hook = _rsaPkcs1HexHook;
  if (hook == null) return null;
  try {
    return hook(
      plain: plain,
      modulusHex: modulusHex,
      exponentHex: exponentHex,
    );
  } catch (_) {
    return null;
  }
}

String? sharedRsaPkcs1B64({
  required String plain,
  required String modulusHex,
  required String exponentHex,
}) {
  final hook = _rsaPkcs1B64Hook;
  if (hook == null) return null;
  try {
    return hook(
      plain: plain,
      modulusHex: modulusHex,
      exponentHex: exponentHex,
    );
  } catch (_) {
    return null;
  }
}

String? sharedAesEcbPkcs7B64({required String plain, required String key}) {
  final hook = _aesEcbPkcs7B64Hook;
  if (hook == null) return null;
  try {
    return hook(plain: plain, key: key);
  } catch (_) {
    return null;
  }
}

(String, String)? sharedParseSpki(String b64Key) {
  final hook = _parseSpkiHook;
  if (hook == null) return null;
  try {
    return hook(b64Key: b64Key);
  } catch (_) {
    return null;
  }
}

Future<String> sharedFetchPlaylistFromSource({
  required String source,
  required String rawId,
}) {
  final hook = _fetchPlaylistHook;
  if (hook == null) {
    throw StateError('Rust playlist bridge is not bound');
  }
  return hook(source: source, rawId: rawId);
}

Future<String> sharedVerifyFallbackConfigSignature({
  required String configJson,
  required String signature,
  String? keyId,
}) {
  final hook = _verifyFallbackConfigHook;
  if (hook == null) {
    throw StateError('Rust fallback verify bridge is not bound');
  }
  return hook(configJson: configJson, signature: signature, keyId: keyId);
}

void bindCloudRustBridge({
  CloudProxyFn? cloudProxy,
  RsaPkcs1HexFn? rsaPkcs1Hex,
  RsaPkcs1B64Fn? rsaPkcs1B64,
  AesEcbPkcs7B64Fn? aesEcbPkcs7B64,
  ParseSpkiFn? parseSpki,
  FetchPlaylistFn? fetchPlaylist,
  VerifyFallbackConfigFn? verifyFallbackConfig,
}) {
  if (cloudProxy != null) _cloudProxyHook = cloudProxy;
  if (rsaPkcs1Hex != null) _rsaPkcs1HexHook = rsaPkcs1Hex;
  if (rsaPkcs1B64 != null) _rsaPkcs1B64Hook = rsaPkcs1B64;
  if (aesEcbPkcs7B64 != null) _aesEcbPkcs7B64Hook = aesEcbPkcs7B64;
  if (parseSpki != null) _parseSpkiHook = parseSpki;
  if (fetchPlaylist != null) _fetchPlaylistHook = fetchPlaylist;
  if (verifyFallbackConfig != null) _verifyFallbackConfigHook = verifyFallbackConfig;
}
