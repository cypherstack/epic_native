import '../internal/json_helpers.dart';

/// The outcome of one `scan` call.
final class EpicScanResult {
  /// Creates a scan result.
  const EpicScanResult({required this.scannedHeight, required this.tipHeight});

  /// Reads the native `epic_wallet_scan` document.
  factory EpicScanResult.fromJson(Map<String, Object?> json) {
    return EpicScanResult(
      scannedHeight: readInt(json['scanned_height'], 'scanned_height'),
      tipHeight: readInt(json['tip_height'], 'tip_height'),
    );
  }

  /// The last height the scan covered. The next call starts here.
  final int scannedHeight;

  /// The chain tip when the scan ran. The wallet is scanned once
  /// [scannedHeight] has reached it.
  final int tipHeight;

  @override
  bool operator ==(Object other) =>
      other is EpicScanResult &&
      other.scannedHeight == scannedHeight &&
      other.tipHeight == tipHeight;

  @override
  int get hashCode => Object.hash(scannedHeight, tipHeight);

  @override
  String toString() =>
      'EpicScanResult(scannedHeight: $scannedHeight, tipHeight: $tipHeight)';
}
