/// The EPIC chain a wallet or an address belongs to.
///
/// The numbers are the `network` values of the native library. They are our
/// own numbering and do not follow the order of `ChainTypes` in epic_core.
enum EpicNetwork {
  /// The main chain. Epicbox addresses start with `q`.
  mainnet(0),

  /// The public test network, Floonet. Epicbox addresses start with `x`.
  floonet(1),

  /// A private test chain with user-chosen parameters.
  userTesting(2),

  /// The chain used by automated tests, with a coinbase maturity of 3.
  automatedTesting(3);

  const EpicNetwork(this.value);

  /// The value passed to the native library.
  final int value;

  /// Whether addresses on this network use the test address version.
  bool get usesTestAddresses => this != mainnet;

  /// The network for a native [value], or an [ArgumentError].
  static EpicNetwork fromValue(int value) {
    for (final network in values) {
      if (network.value == value) return network;
    }
    throw ArgumentError.value(value, 'value', 'not a EPIC network');
  }
}
