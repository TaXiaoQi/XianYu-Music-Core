class PluginEngineException implements Exception {
  final String message;
  PluginEngineException(this.message);

  @override
  String toString() => message;
}

class LxSongLevelError extends PluginEngineException {
  LxSongLevelError(super.message);
}
