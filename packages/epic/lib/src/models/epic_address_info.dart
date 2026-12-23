import '../internal/json_helpers.dart';

/// A wallet's Epicbox address.
final class EpicAddressInfo {
  /// Creates an address record.
  const EpicAddressInfo({required this.epicboxAddress, required this.publicKey});

  /// Reads the native `epic_wallet_get_address` document.
  factory EpicAddressInfo.fromJson(Map<String, Object?> json) {
    return EpicAddressInfo(
      epicboxAddress: readString(json['epicbox_address'], 'epicbox_address'),
      publicKey: readString(json['public_key'], 'public_key'),
    );
  }

  /// The address to give a sender: `epicbox://` followed by [publicKey].
  final String epicboxAddress;

  /// The address's public key in the form EPIC wallets show it, 52
  /// characters. It starts with `q` on mainnet and `x` on the test
  /// networks.
  final String publicKey;

  @override
  bool operator ==(Object other) =>
      other is EpicAddressInfo &&
      other.epicboxAddress == epicboxAddress &&
      other.publicKey == publicKey;

  @override
  int get hashCode => Object.hash(epicboxAddress, publicKey);

  @override
  String toString() => 'EpicAddressInfo($epicboxAddress)';
}
