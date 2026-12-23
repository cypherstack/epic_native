import 'epic_network.dart';

/// How to open or create a wallet: where its files are, which chain it is
/// on and which node it talks to.
///
/// This maps to the `config_json` argument of the native library.
final class EpicWalletConfig {
  /// Creates a configuration.
  const EpicWalletConfig({
    required this.walletDir,
    required this.network,
    required this.nodeUrl,
    this.nodeApiSecret,
    this.networkEnabled = true,
  });

  /// The directory that holds the wallet. The files live in its `wallet_data`
  /// subdirectory and nothing else in it is touched. It must not be empty.
  ///
  /// That is epic_native's layout. A backend without a file
  /// system takes this as the name of the wallet's storage, whatever form
  /// that has; it still must not be empty, and the same string names the
  /// same wallet in `open` and `delete`.
  final String walletDir;

  /// The chain the wallet is on.
  final EpicNetwork network;

  /// The `http://` or `https://` base URL of a node's API.
  final String nodeUrl;

  /// The node's foreign API secret, or null for none.
  final String? nodeApiSecret;

  /// Whether the wallet may use the network. When false, every operation
  /// that would contact the node, another wallet or the Epicbox relay fails
  /// at once with an `EpicNodeException` whose `details['reason']` is
  /// `network_disabled`, and no connection is opened. [nodeUrl] must still
  /// be a valid URL. Change it later with `EpicWalletApi.updateNetwork`.
  final bool networkEnabled;

  /// The `config_json` document of the native library.
  Map<String, Object?> toJson() => <String, Object?>{
    'wallet_dir': walletDir,
    'network': network.value,
    'node_url': nodeUrl,
    'node_api_secret': nodeApiSecret,
    'network_enabled': networkEnabled,
  };

  @override
  bool operator ==(Object other) =>
      other is EpicWalletConfig &&
      other.walletDir == walletDir &&
      other.network == network &&
      other.nodeUrl == nodeUrl &&
      other.nodeApiSecret == nodeApiSecret &&
      other.networkEnabled == networkEnabled;

  @override
  int get hashCode =>
      Object.hash(walletDir, network, nodeUrl, nodeApiSecret, networkEnabled);

  /// Leaves out the API secret, which must not end up in logs.
  @override
  String toString() =>
      'EpicWalletConfig(walletDir: $walletDir, network: ${network.name}, '
      'nodeUrl: $nodeUrl, '
      'nodeApiSecret: ${nodeApiSecret == null ? 'none' : 'set'}, '
      'networkEnabled: $networkEnabled)';
}
