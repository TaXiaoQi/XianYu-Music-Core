import 'cloud_credentials_store.dart';
import 'cloud_provider.dart';
import 'cloud_providers/aliyun_provider.dart';
import 'cloud_providers/baidu_provider.dart';
import 'cloud_providers/ecloud189_provider.dart';
import 'cloud_providers/lanzou_provider.dart';
import 'cloud_providers/mobile139_provider.dart';
import 'cloud_providers/pan123_provider.dart';
import 'cloud_providers/pikpak_provider.dart';
import 'cloud_providers/quark_provider.dart';
import 'cloud_providers/thunder_provider.dart';
import 'cloud_providers/uc_provider.dart';
import 'cloud_providers/weiyun_provider.dart';

/// 构建网盘 provider 实例列表（共享同一 credentials store）。
List<CloudProvider> createCloudProviders(
  CloudCredentialsStore credentialsStore,
) {
  return [
    BaiduProvider(credentialsStore: credentialsStore),
    AliyunProvider(credentialsStore: credentialsStore),
    QuarkProvider(credentialsStore: credentialsStore),
    UcProvider(credentialsStore: credentialsStore),
    Ecloud189Provider(credentialsStore: credentialsStore),
    Mobile139Provider(credentialsStore: credentialsStore),
    ThunderProvider(credentialsStore: credentialsStore),
    Pan123Provider(credentialsStore: credentialsStore),
    PikpakProvider(credentialsStore: credentialsStore),
    LanzouProvider(credentialsStore: credentialsStore),
    WeiyunProvider(credentialsStore: credentialsStore),
  ];
}

/// 默认单例 provider 列表（无 Riverpod 注入场景/测试用）。
final List<CloudProvider> cloudProviders = createCloudProviders(
  CloudCredentialsStore.instance,
);

CloudProvider? cloudProviderByIdIn(
  Iterable<CloudProvider> providers,
  String id,
) {
  for (final p in providers) {
    if (p.id == id) return p;
  }
  return null;
}
