import '../internal/json_helpers.dart';

/// The tip of the chain as the wallet's node reports it.
final class EpicChainTip {
  /// Creates a chain tip.
  const EpicChainTip({required this.height, required this.hash});

  /// Reads the native `epic_wallet_get_chain_height` document.
  factory EpicChainTip.fromJson(Map<String, Object?> json) {
    return EpicChainTip(
      height: readInt(json['height'], 'height'),
      hash: readString(json['hash'], 'hash'),
    );
  }

  /// The height of the tip block.
  final int height;

  /// The hash of the tip block.
  final String hash;

  @override
  bool operator ==(Object other) =>
      other is EpicChainTip && other.height == height && other.hash == hash;

  @override
  int get hashCode => Object.hash(height, hash);

  @override
  String toString() => 'EpicChainTip(height: $height, hash: $hash)';
}
