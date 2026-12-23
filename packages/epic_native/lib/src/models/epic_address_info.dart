import '../internal/json_helpers.dart';
import 'epicbox_server.dart';

/// One of a wallet's Epicbox addresses.
///
/// An Epicbox address is a public key on a server: [publicKey] comes from
/// the wallet, and the server is the one the wallet listens on. See
/// [addressOn].
final class EpicAddressInfo {
  /// Creates an address record.
  const EpicAddressInfo({required this.publicKey, required this.index});

  /// Reads the native `epic_wallet_get_address` document.
  factory EpicAddressInfo.fromJson(Map<String, Object?> json) {
    return EpicAddressInfo(
      publicKey: readString(json['public_key'], 'public_key'),
      index: readInt(json['index'], 'index'),
    );
  }

  /// The address's public key in the form EPIC wallets show it, 52
  /// characters.
  final String publicKey;

  /// The derivation index of the address. A listener subscribes to index 0.
  final int index;

  /// The address to give a sender when this wallet listens on [server]:
  /// `<publicKey>@<domain>`, with `:<port>` unless the port is 443.
  String addressOn(EpicboxServer server) => server.addressOf(publicKey);

  @override
  bool operator ==(Object other) =>
      other is EpicAddressInfo &&
      other.publicKey == publicKey &&
      other.index == index;

  @override
  int get hashCode => Object.hash(publicKey, index);

  @override
  String toString() => 'EpicAddressInfo($publicKey, index: $index)';
}
