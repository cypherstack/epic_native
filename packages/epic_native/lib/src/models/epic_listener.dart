import '../internal/json_helpers.dart';

/// What an Epicbox listener is doing.
enum EpicListenerStatus {
  /// It has been started and its connection is not set up yet.
  starting,

  /// It is connected, or trying to stay connected, to the relay.
  running,

  /// It has been told to stop and has not ended yet.
  stopping,

  /// It has ended, or there is no listener with that id.
  exited;

  /// The status for a native name. An unknown name reads as [exited].
  static EpicListenerStatus parse(String value) {
    for (final status in values) {
      if (status.name == value) return status;
    }
    return exited;
  }
}

/// The Epicbox listener of this process.
///
/// There is one at a time, for one wallet. It is known by [id], so code
/// that did not start it (after a hot restart, say) can still stop it.
final class EpicListenerInfo {
  /// Creates a listener record.
  const EpicListenerInfo({required this.id, required this.walletHandle});

  /// Reads the native `epic_listener_start` or `epic_listener_current`
  /// document. Returns null when it names no listener.
  static EpicListenerInfo? fromJson(Map<String, Object?> json) {
    final id = readOptionalInt(json['listener_id'], 'listener_id');
    if (id == null) return null;
    return EpicListenerInfo(
      id: id,
      walletHandle: readInt(json['handle'], 'handle'),
    );
  }

  /// The listener's id. Ids are not reused within a process.
  final int id;

  /// The native handle of the wallet it listens for. It tells whether two
  /// listeners belong to the same open wallet, and nothing else.
  final int walletHandle;

  @override
  bool operator ==(Object other) =>
      other is EpicListenerInfo &&
      other.id == id &&
      other.walletHandle == walletHandle;

  @override
  int get hashCode => Object.hash(id, walletHandle);

  @override
  String toString() => 'EpicListenerInfo(id: $id)';
}

/// The outcome of stopping a listener.
final class EpicListenerStop {
  /// Creates a stop result.
  const EpicListenerStop({required this.stopped, this.error});

  /// Reads the native `epic_listener_stop` document.
  factory EpicListenerStop.fromJson(Map<String, Object?> json) {
    return EpicListenerStop(
      stopped: readBool(json['stopped'], 'stopped'),
      error: readOptionalString(json['error'], 'error'),
    );
  }

  /// True once the listener is gone. False when it is still stopping: its
  /// connection to the relay can take up to a minute to end. It stays
  /// registered then, and stopping it again waits again.
  final bool stopped;

  /// Why the listener ended, when it ended on its own and not because it
  /// was stopped. Null otherwise.
  final String? error;

  @override
  bool operator ==(Object other) =>
      other is EpicListenerStop &&
      other.stopped == stopped &&
      other.error == error;

  @override
  int get hashCode => Object.hash(stopped, error);

  @override
  String toString() => 'EpicListenerStop(stopped: $stopped, error: $error)';
}
