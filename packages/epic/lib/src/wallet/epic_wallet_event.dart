import '../models/epic_scan_result.dart';
import 'epic_wallet_api.dart';

/// Something that happened to an [EpicWalletApi]. Listen with
/// [EpicWalletApi.events].
sealed class EpicWalletEvent {
  const EpicWalletEvent();
}

/// A scan began to run. Operations are queued, so this comes when the scan
/// reaches the front of the queue, not when `scan` was called.
final class EpicScanStarted extends EpicWalletEvent {
  /// Creates the event.
  const EpicScanStarted({required this.startHeight, required this.blockCount});

  /// The height the scan was asked to start from.
  final int startHeight;

  /// The number of blocks the scan was asked to cover.
  final int blockCount;

  @override
  String toString() =>
      'EpicScanStarted(startHeight: $startHeight, blockCount: $blockCount)';
}

/// A scan ended, successfully or not.
final class EpicScanFinished extends EpicWalletEvent {
  /// Creates the event.
  const EpicScanFinished({this.result, this.error, this.stackTrace});

  /// The result, or null when the scan failed.
  final EpicScanResult? result;

  /// The error, or null when the scan succeeded.
  final Object? error;

  /// The stack trace of [error], or null when the scan succeeded.
  final StackTrace? stackTrace;

  @override
  String toString() => 'EpicScanFinished(result: $result, error: $error)';
}

/// The wallet was closed. It is the last event of the stream.
final class EpicWalletClosed extends EpicWalletEvent {
  /// Creates the event.
  const EpicWalletClosed();

  @override
  String toString() => 'EpicWalletClosed()';
}
