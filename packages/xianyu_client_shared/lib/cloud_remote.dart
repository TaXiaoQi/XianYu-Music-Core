// 网盘业务执行桥：Dart 经 flutter_rust_bridge 调内嵌 Rust 实现
// （rust/src/cloud 十盘业务）。
//
// 各盘 provider 的业务方法经本文件的 rust* 函数一行转发，rust 是唯一
// 实现：失败直接抛 CloudException（文案来自 Rust 错误通道，中文面向
// 用户），无本地回退。请求/响应沿用 Server 版契约：
// reqJson = {provider, op, cred, params}；响应 = {result, rotated_cred?}。
//
// 凭据轮换：rust 刷新的凭据（如阿里 refresh_token）经响应顶层
// rotated_cred 带回，本文件负责回写本地凭据存储。

import 'dart:convert';

import 'client_hooks.dart';
import 'cloud_bridge.dart';
import 'json_safe.dart';

import 'cloud_credentials_store.dart';
import 'cloud_provider.dart';
import 'cloud_types.dart';

/// rotated_cred 回写：rust 刷新的凭据落盘。
/// accountId 定位规则：优先 cred 内冗余的 accountId 键（阿里登录时存入）；
/// 夸克/UC 等凭据不冗余该键，按凭据内容匹配绑定账号（cred 取自存储原样、
/// 轮换只发生在响应后，全等即同账号）；免登录分享直链无凭据，跳过回写。
Future<void> _applyRotatedCred(
  String provider,
  Map<String, String> cred,
  Map<String, dynamic> data,
  CloudCredentialsStore? credentialsStore,
) async {
  final store = credentialsStore ?? CloudCredentialsStore.instance;
  final rotated = data['rotated_cred'];
  if (rotated is! Map<String, dynamic> || rotated.isEmpty) return;
  var accountId = cred['accountId'] ?? '';
  if (accountId.isEmpty || accountId == '_') {
    accountId = await _matchAccountByCred(provider, cred, store);
  }
  sharedLogInfo(
    'cloud',
    '凭据轮换回写 provider=$provider accountId=$accountId rotatedKeys=${rotated.keys.toList()}',
  );
  if (accountId.isEmpty) return;
  await store.updateCred(
    provider,
    accountId,
    rotated.map((k, v) => MapEntry(k, v.toString())),
  );
}

/// 凭据内容匹配账号：逐账号全等比对存储凭据与本次请求凭据。
Future<String> _matchAccountByCred(
  String provider,
  Map<String, String> cred,
  CloudCredentialsStore credentialsStore,
) async {
  if (cred.isEmpty) return '';
  final accounts = await credentialsStore.accountsFor(provider);
  for (final a in accounts) {
    final c = a.cred;
    if (c.length == cred.length &&
        c.entries.every((e) => cred[e.key] == e.value)) {
      return a.accountId;
    }
  }
  return '';
}

/// 公共执行器：构造 reqJson → rust cloud_proxy → 解包出顶层载荷。
/// cred 可空（免登录分享链路），空时传 {}。
Future<Map<String, dynamic>> _callRust(
  String provider,
  String op,
  Map<String, String>? cred,
  Map<String, dynamic> params,
  CloudCredentialsStore? credentialsStore,
) async {
  final reqJson = jsonEncode({
    'provider': provider,
    'op': op,
    'cred': cred ?? const <String, String>{},
    'params': params,
  });
  String out;
  try {
    out = await sharedCloudProxy(reqJson: reqJson);
  } catch (e) {
    // frb 对 Result<_, String> 错误通道直接 throw String（即 rust 中文文案）；
    // 其余异常（FFI 内部错误等）取 toString。
    throw CloudException(e is String ? e : e.toString());
  }
  final data = jsonDecode(out);
  if (data is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  await _applyRotatedCred(provider, cred ?? const {}, data, credentialsStore);
  return data;
}

CloudFile _fileFromJson(Map<String, dynamic> j) => CloudFile.fromJson(j);

CloudListResult _listResultFromJson(Map<String, dynamic> result) {
  final files = jsonMapList(result['files']).map(_fileFromJson).toList();
  final cursor = result['nextCursor']?.toString();
  return CloudListResult(
    files: files,
    nextCursor: (cursor == null || cursor.isEmpty) ? null : cursor,
  );
}

CloudShareParse _shareParseFromJson(Map<String, dynamic> result) {
  final files = jsonMapList(result['files']).map(_fileFromJson).toList();
  return CloudShareParse(
    providerId: (result['providerId'] ?? '').toString(),
    files: files,
    shareId: result['shareId']?.toString(),
    shareToken: result['shareToken']?.toString(),
    passcode: result['passcode']?.toString(),
    directPlayable: result['directPlayable'] == true,
  );
}

CloudDirectLink _directLinkFromJson(Map<String, dynamic> result) {
  final headers = jsonStringMap(result['headers']) ?? const <String, String>{};
  final expireMs = jsonNullableInt(result['expireAt']);
  return CloudDirectLink(
    url: (result['url'] ?? '').toString(),
    headers: headers,
    fileName: result['fileName']?.toString(),
    size: jsonNullableInt(result['size']),
    expireAt: expireMs == null
        ? null
        : DateTime.fromMillisecondsSinceEpoch(expireMs),
  );
}

/// 凭据有效性检查。
Future<bool> rustValidate(
  String provider,
  Map<String, String> cred, {
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(
    provider,
    'validate',
    cred,
    const <String, dynamic>{},
    credentialsStore,
  );
  final result = data['result'];
  return result is Map<String, dynamic> && result['valid'] == true;
}

/// 列目录。
Future<CloudListResult> rustListDir(
  String provider,
  Map<String, String> cred,
  String path, {
  String? cursor,
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'list_dir', cred, {
    'path': path,
    if (cursor != null && cursor.isNotEmpty) 'cursor': cursor,
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  return _listResultFromJson(result);
}

/// 全盘文件名搜索（仅 supportsSearch 的盘转发）。
Future<CloudListResult> rustSearchFiles(
  String provider,
  Map<String, String> cred,
  String keyword, {
  String? cursor,
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'search_files', cred, {
    'keyword': keyword,
    if (cursor != null && cursor.isNotEmpty) 'cursor': cursor,
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  return _listResultFromJson(result);
}

/// 分享链接解析。绝大多数盘免凭据；需登录态的盘（如百度）经 [cred] 携带。
Future<CloudShareParse> rustParseShare(
  String provider,
  String url,
  String? pwd, {
  Map<String, String>? cred,
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'parse_share', cred, {
    'url': url,
    if (pwd != null && pwd.isNotEmpty) 'pwd': pwd,
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  return _shareParseFromJson(result);
}

/// 转存分享文件。
Future<List<CloudFile>> rustTransferShare(
  String provider,
  Map<String, String> cred,
  CloudShareParse share, {
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'transfer_share', cred, {
    'share': {
      'shareId': share.shareId,
      'shareToken': share.shareToken,
      'passcode': share.passcode,
      'files': share.files.map((f) => f.toJson()).toList(),
    },
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  return jsonMapList(result['files']).map(_fileFromJson).toList();
}

/// 我的网盘文件直链。
Future<CloudDirectLink> rustDirectLink(
  String provider,
  Map<String, String> cred,
  CloudFile file, {
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'direct_link', cred, {
    'file': file.toJson(),
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  // 阿里直链附带 CDN 探测诊断（cdnProbe）：排查封面/歌词预探断流问题。
  final cdnProbe = result['cdnProbe'];
  if (cdnProbe != null) {
    sharedLogDebug(
      'cloud',
      '[direct-link] cdnProbe=$cdnProbe host=${Uri.tryParse((result['url'] ?? '').toString())?.host}',
    );
  }
  return _directLinkFromJson(result);
}

/// 分享文件免转存直链。
Future<CloudDirectLink> rustShareDirectLink(
  String provider,
  Map<String, String>? cred,
  CloudShareParse share,
  CloudFile file, {
  CloudCredentialsStore? credentialsStore,
}) async {
  final data = await _callRust(provider, 'share_direct_link', cred, {
    'share': {
      'shareId': share.shareId,
      'shareToken': share.shareToken,
      'passcode': share.passcode,
      'files': share.files.map((f) => f.toJson()).toList(),
    },
    'file': file.toJson(),
  }, credentialsStore);
  final result = data['result'];
  if (result is! Map<String, dynamic>) {
    throw const CloudException('网盘数据解析失败');
  }
  return _directLinkFromJson(result);
}

/// Rust 桥接网盘公共骨架：承载十盘完全一致的 rust* 一行转发默认实现。
///
/// 各盘子类仍继承 [CloudProvider] 并对外暴露同名同签名方法；个别盘有特殊
/// 逻辑（如百度 `parseShareLink` 携带凭据）时保留自身 override 覆盖即可。
abstract class RustBridgeCloudProvider extends CloudProvider {
  RustBridgeCloudProvider({super.credentialsStore});

  /// 是否开放免转存分享直链（仅声明支持的盘开启，其余保持基类不支持异常）。
  bool get shareDirectLinkEnabled => false;

  @override
  Future<bool> validate(Map<String, String> cred) =>
      rustValidate(id, cred, credentialsStore: credentialsStore);

  @override
  Future<CloudListResult> listDir(
    Map<String, String> cred,
    String path, {
    String? cursor,
  }) => rustListDir(
    id,
    cred,
    path,
    cursor: cursor,
    credentialsStore: credentialsStore,
  );

  @override
  Future<CloudShareParse> parseShareLink(String url, String? pwd) =>
      rustParseShare(id, url, pwd, credentialsStore: credentialsStore);

  @override
  Future<List<CloudFile>> transferShareFiles(
    Map<String, String> cred,
    CloudShareParse share,
  ) => rustTransferShare(id, cred, share, credentialsStore: credentialsStore);

  @override
  Future<CloudDirectLink> getDirectLink(
    Map<String, String> cred,
    CloudFile file,
  ) => rustDirectLink(id, cred, file, credentialsStore: credentialsStore);

  @override
  Future<CloudListResult> searchFiles(
    Map<String, String> cred,
    String keyword, {
    String? cursor,
  }) {
    if (!supportsSearch) {
      return super.searchFiles(cred, keyword, cursor: cursor);
    }
    return rustSearchFiles(
      id,
      cred,
      keyword,
      cursor: cursor,
      credentialsStore: credentialsStore,
    );
  }

  @override
  Future<CloudDirectLink> getShareDirectLink(
    Map<String, String>? cred,
    CloudShareParse share,
    CloudFile file,
  ) {
    if (!shareDirectLinkEnabled) {
      return super.getShareDirectLink(cred, share, file);
    }
    return rustShareDirectLink(
      id,
      cred,
      share,
      file,
      credentialsStore: credentialsStore,
    );
  }
}
