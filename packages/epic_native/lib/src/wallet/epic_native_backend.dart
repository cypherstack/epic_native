import 'package:epic_native/epic.dart';

import 'epic_wallet_client.dart';

/// The native backend as a [EpicWalletBackend]. Every method calls the
/// static member of the same name on [EpicWalletClient], so the two are
/// interchangeable; take this one where code should not depend on the
/// backend.
final class EpicNativeBackend implements EpicWalletBackend {
  /// The backend. It holds no state.
  const EpicNativeBackend();

  @override
  Future<String> generateMnemonic({int wordCount = 24}) =>
      EpicWalletClient.generateMnemonic(wordCount: wordCount);

  @override
  Future<EpicMnemonicValidation> validateMnemonic(String mnemonic) =>
      EpicWalletClient.validateMnemonic(mnemonic);

  @override
  Future<EpicAddressValidation> validateAddress(
    String address,
    EpicNetwork network,
  ) => EpicWalletClient.validateAddress(address, network);

  @override
  EpicAddressValidation validateAddressSync(
    String address,
    EpicNetwork network,
  ) => EpicWalletClient.validateAddressSync(address, network);

  @override
  Future<EpicNodeInfo> testNodeConnection({
    required String nodeUrl,
    String? apiSecret,
    required EpicNetwork network,
  }) => EpicWalletClient.testNodeConnection(
    nodeUrl: nodeUrl,
    apiSecret: apiSecret,
    network: network,
  );

  @override
  Future<EpicWalletClient> create({
    required EpicWalletConfig config,
    String? mnemonic,
    required String password,
  }) => EpicWalletClient.create(
    config: config,
    mnemonic: mnemonic,
    password: password,
  );

  @override
  Future<EpicWalletClient> open({
    required EpicWalletConfig config,
    required String password,
  }) => EpicWalletClient.open(config: config, password: password);

  @override
  Future<void> delete({required String walletDir}) =>
      EpicWalletClient.delete(walletDir: walletDir);

  @override
  Future<EpicSlatepack> encodeSlatepackWithoutWallet(
    String slateJson,
    EpicNetwork network,
  ) => EpicWalletClient.encodeSlatepackWithoutWallet(slateJson, network);

  @override
  Future<EpicSlatepackInfo> decodeSlatepackWithoutWallet(
    String armored,
    EpicNetwork network,
  ) => EpicWalletClient.decodeSlatepackWithoutWallet(armored, network);

  @override
  EpicListenerInfo? currentListener() => EpicWalletClient.currentListener();

  @override
  EpicListenerStatus listenerStatus(int listenerId) =>
      EpicWalletClient.listenerStatus(listenerId);

  @override
  Future<EpicListenerStop> stopListener(int listenerId) =>
      EpicWalletClient.stopListener(listenerId);
}
