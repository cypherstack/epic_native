/// The EPIC chain a wallet or an address belongs to.
///
/// The numbers are the `network` values of the native library. They are our
/// own numbering and do not follow the order of `ChainTypes` in epic_core.
///
/// The wallet library keeps one network per process: while a wallet is
/// open, a wallet or an Epicbox address of another network is refused.
enum EpicNetwork {
  /// The main chain.
  mainnet(0),

  /// The public test network, Floonet. Its Epicbox addresses carry a
  /// version of their own, so a Floonet address is not valid on another
  /// network and the other way round.
  floonet(1),

  /// A private test chain with user-chosen parameters.
  userTesting(2),

  /// The chain used by automated tests, with a coinbase maturity of 3.
  automatedTesting(3);

  const EpicNetwork(this.value);

  /// The value passed to the native library.
  final int value;

  /// The network for a native [value], or an [ArgumentError].
  static EpicNetwork fromValue(int value) {
    for (final network in values) {
      if (network.value == value) return network;
    }
    throw ArgumentError.value(value, 'value', 'not an EPIC network');
  }
}
