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
typedef LxSearchFn = Future<String> Function({
  required String source,
  required String keyword,
  required int limit,
});
typedef TxSearchAlbumsFn = Future<String> Function({
  required String keyword,
  required int page,
  required int limit,
});
typedef TxAlbumSongsFn = Future<String> Function({
  required String albumMid,
  required int page,
  required int limit,
});
typedef TxBatchTrackIntervalFn = Future<String> Function({
  required String songIdsJson,
});
typedef LxSearchPlaylistsFn = Future<String> Function({
  required String source,
  required String keyword,
  required int page,
  required int limit,
});
typedef LxPlaylistTracksFn = Future<String> Function({
  required String source,
  required String playlistId,
  required int page,
  required int limit,
});
typedef LxToplistBoardsFn = Future<String> Function({
  required List<String> sources,
});
typedef LxToplistBoardSongsFn = Future<String> Function({
  required String source,
  required String boardId,
  required int page,
  required int limit,
});
typedef LxRecommendSheetTagsFn = Future<String> Function({
  required List<String> sources,
});
typedef LxRecommendSheetsByTagFn = Future<String> Function({
  required String source,
  required String tagId,
  required String digest,
  required int page,
});
typedef ResolveQsPlayFn = Future<String> Function({
  required String trackId,
  required String quality,
});
typedef SanitizeMediaUrlFn = String Function({required String url});
typedef NormalizeMediaRequestHeadersFn = String? Function({
  required String url,
  required String headersJson,
});
typedef PluginCookieHeaderFn = Future<String> Function({
  required String dataDir,
  required String domain,
});
typedef GetLibraryFoldersFn = Future<String> Function({required String dbPath});
typedef AddLibraryFolderFn = Future<void> Function({
  required String dbPath,
  required String path,
});
typedef RemoveLibraryFolderFn = Future<void> Function({
  required String dbPath,
  required String path,
});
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
GetLibraryFoldersFn? _getLibraryFoldersHook;
AddLibraryFolderFn? _addLibraryFolderHook;
RemoveLibraryFolderFn? _removeLibraryFolderHook;
ResolveQsPlayFn? _resolveQsPlayHook;
SanitizeMediaUrlFn? _sanitizeMediaUrlHook;
NormalizeMediaRequestHeadersFn? _normalizeMediaRequestHeadersHook;
PluginCookieHeaderFn? _pluginCookieHeaderHook;
LxSearchFn? _lxSearchHook;
TxSearchAlbumsFn? _txSearchAlbumsHook;
TxAlbumSongsFn? _txAlbumSongsHook;
TxBatchTrackIntervalFn? _txBatchTrackIntervalHook;
LxSearchPlaylistsFn? _lxSearchPlaylistsHook;
LxPlaylistTracksFn? _lxPlaylistTracksHook;
LxToplistBoardsFn? _lxToplistBoardsHook;
LxToplistBoardSongsFn? _lxToplistBoardSongsHook;
LxRecommendSheetTagsFn? _lxRecommendSheetTagsHook;
LxRecommendSheetsByTagFn? _lxRecommendSheetsByTagHook;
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


Future<String> sharedLxSearch({required String source, required String keyword, required int limit}) {
  final hook = _lxSearchHook;
  if (hook == null) throw StateError('Rust lxSearch bridge is not bound');
  return hook(source: source, keyword: keyword, limit: limit);
}
Future<String> sharedTxSearchAlbums({required String keyword, required int page, required int limit}) {
  final hook = _txSearchAlbumsHook;
  if (hook == null) throw StateError('Rust txSearchAlbums bridge is not bound');
  return hook(keyword: keyword, page: page, limit: limit);
}
Future<String> sharedTxAlbumSongs({required String albumMid, required int page, required int limit}) {
  final hook = _txAlbumSongsHook;
  if (hook == null) throw StateError('Rust txAlbumSongs bridge is not bound');
  return hook(albumMid: albumMid, page: page, limit: limit);
}
Future<String> sharedTxBatchTrackInterval({required String songIdsJson}) {
  final hook = _txBatchTrackIntervalHook;
  if (hook == null) throw StateError('Rust txBatchTrackInterval bridge is not bound');
  return hook(songIdsJson: songIdsJson);
}
Future<String> sharedLxSearchPlaylists({required String source, required String keyword, required int page, required int limit}) {
  final hook = _lxSearchPlaylistsHook;
  if (hook == null) throw StateError('Rust lxSearchPlaylists bridge is not bound');
  return hook(source: source, keyword: keyword, page: page, limit: limit);
}
Future<String> sharedLxPlaylistTracks({required String source, required String playlistId, required int page, required int limit}) {
  final hook = _lxPlaylistTracksHook;
  if (hook == null) throw StateError('Rust lxPlaylistTracks bridge is not bound');
  return hook(source: source, playlistId: playlistId, page: page, limit: limit);
}
Future<String> sharedLxToplistBoards({required List<String> sources}) {
  final hook = _lxToplistBoardsHook;
  if (hook == null) throw StateError('Rust lxToplistBoards bridge is not bound');
  return hook(sources: sources);
}
Future<String> sharedLxToplistBoardSongs({required String source, required String boardId, required int page, required int limit}) {
  final hook = _lxToplistBoardSongsHook;
  if (hook == null) throw StateError('Rust lxToplistBoardSongs bridge is not bound');
  return hook(source: source, boardId: boardId, page: page, limit: limit);
}
Future<String> sharedLxRecommendSheetTags({required List<String> sources}) {
  final hook = _lxRecommendSheetTagsHook;
  if (hook == null) throw StateError('Rust lxRecommendSheetTags bridge is not bound');
  return hook(sources: sources);
}
Future<String> sharedLxRecommendSheetsByTag({required String source, required String tagId, required String digest, required int page}) {
  final hook = _lxRecommendSheetsByTagHook;
  if (hook == null) throw StateError('Rust lxRecommendSheetsByTag bridge is not bound');
  return hook(source: source, tagId: tagId, digest: digest, page: page);
}


Future<String> sharedResolveQsPlay({required String trackId, required String quality}) {
  final hook = _resolveQsPlayHook;
  if (hook == null) throw StateError('Rust resolveQsPlay bridge is not bound');
  return hook(trackId: trackId, quality: quality);
}
String? sharedSanitizeMediaUrl({required String url}) => _sanitizeMediaUrlHook?.call(url: url);
String? sharedNormalizeMediaRequestHeaders({required String url, required String headersJson}) =>
    _normalizeMediaRequestHeadersHook?.call(url: url, headersJson: headersJson);
Future<String> sharedPluginCookieHeader({required String dataDir, required String domain}) {
  final hook = _pluginCookieHeaderHook;
  if (hook == null) throw StateError('Rust plugin cookie bridge is not bound');
  return hook(dataDir: dataDir, domain: domain);
}


Future<String> sharedGetLibraryFolders({required String dbPath}) {
  final hook = _getLibraryFoldersHook;
  if (hook == null) throw StateError('Rust getLibraryFolders bridge is not bound');
  return hook(dbPath: dbPath);
}
Future<void> sharedAddLibraryFolder({required String dbPath, required String path}) {
  final hook = _addLibraryFolderHook;
  if (hook == null) throw StateError('Rust addLibraryFolder bridge is not bound');
  return hook(dbPath: dbPath, path: path);
}
Future<void> sharedRemoveLibraryFolder({required String dbPath, required String path}) {
  final hook = _removeLibraryFolderHook;
  if (hook == null) throw StateError('Rust removeLibraryFolder bridge is not bound');
  return hook(dbPath: dbPath, path: path);
}

void bindCloudRustBridge({
  CloudProxyFn? cloudProxy,
  RsaPkcs1HexFn? rsaPkcs1Hex,
  RsaPkcs1B64Fn? rsaPkcs1B64,
  AesEcbPkcs7B64Fn? aesEcbPkcs7B64,
  ParseSpkiFn? parseSpki,
  FetchPlaylistFn? fetchPlaylist,
  VerifyFallbackConfigFn? verifyFallbackConfig,
  GetLibraryFoldersFn? getLibraryFolders,
  AddLibraryFolderFn? addLibraryFolder,
  RemoveLibraryFolderFn? removeLibraryFolder,
  ResolveQsPlayFn? resolveQsPlay,
  SanitizeMediaUrlFn? sanitizeMediaUrl,
  NormalizeMediaRequestHeadersFn? normalizeMediaRequestHeaders,
  PluginCookieHeaderFn? pluginCookieHeader,
  LxSearchFn? lxSearch,
  TxSearchAlbumsFn? txSearchAlbums,
  TxAlbumSongsFn? txAlbumSongs,
  TxBatchTrackIntervalFn? txBatchTrackInterval,
  LxSearchPlaylistsFn? lxSearchPlaylists,
  LxPlaylistTracksFn? lxPlaylistTracks,
  LxToplistBoardsFn? lxToplistBoards,
  LxToplistBoardSongsFn? lxToplistBoardSongs,
  LxRecommendSheetTagsFn? lxRecommendSheetTags,
  LxRecommendSheetsByTagFn? lxRecommendSheetsByTag,
}) {
  if (cloudProxy != null) _cloudProxyHook = cloudProxy;
  if (rsaPkcs1Hex != null) _rsaPkcs1HexHook = rsaPkcs1Hex;
  if (rsaPkcs1B64 != null) _rsaPkcs1B64Hook = rsaPkcs1B64;
  if (aesEcbPkcs7B64 != null) _aesEcbPkcs7B64Hook = aesEcbPkcs7B64;
  if (parseSpki != null) _parseSpkiHook = parseSpki;
  if (fetchPlaylist != null) _fetchPlaylistHook = fetchPlaylist;
  if (verifyFallbackConfig != null) _verifyFallbackConfigHook = verifyFallbackConfig;
  if (getLibraryFolders != null) _getLibraryFoldersHook = getLibraryFolders;
  if (addLibraryFolder != null) _addLibraryFolderHook = addLibraryFolder;
  if (removeLibraryFolder != null) _removeLibraryFolderHook = removeLibraryFolder;
  if (resolveQsPlay != null) _resolveQsPlayHook = resolveQsPlay;
  if (sanitizeMediaUrl != null) _sanitizeMediaUrlHook = sanitizeMediaUrl;
  if (normalizeMediaRequestHeaders != null) _normalizeMediaRequestHeadersHook = normalizeMediaRequestHeaders;
  if (pluginCookieHeader != null) _pluginCookieHeaderHook = pluginCookieHeader;
  if (lxSearch != null) _lxSearchHook = lxSearch;
  if (txSearchAlbums != null) _txSearchAlbumsHook = txSearchAlbums;
  if (txAlbumSongs != null) _txAlbumSongsHook = txAlbumSongs;
  if (txBatchTrackInterval != null) _txBatchTrackIntervalHook = txBatchTrackInterval;
  if (lxSearchPlaylists != null) _lxSearchPlaylistsHook = lxSearchPlaylists;
  if (lxPlaylistTracks != null) _lxPlaylistTracksHook = lxPlaylistTracks;
  if (lxToplistBoards != null) _lxToplistBoardsHook = lxToplistBoards;
  if (lxToplistBoardSongs != null) _lxToplistBoardSongsHook = lxToplistBoardSongs;
  if (lxRecommendSheetTags != null) _lxRecommendSheetTagsHook = lxRecommendSheetTags;
  if (lxRecommendSheetsByTag != null) _lxRecommendSheetsByTagHook = lxRecommendSheetsByTag;
}
