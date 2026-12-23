import '../internal/json_helpers.dart';

/// What an Epicbox listener is doing.
enum EpicListenerStatus {
  /// It has been started and is not subscribed to its address yet.
  starting,

  /// It is connected to the server and subscribed to the wallet's address.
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

/// The Epicbox listener of a wallet.
///
/// A wallet has one at a time. It is known by [id], which is all it takes
/// to ask for its status or to stop it.
final class EpicListenerInfo {
  /// Creates a listener record.
  const EpicListenerInfo({
    required this.id,
    required this.walletHandle,
    required this.address,
  });

  /// Reads the native `epic_listener_start` or `epic_listener_current`
  /// document. Returns null when it names no listener.
  static EpicListenerInfo? fromJson(Map<String, Object?> json) {
    final id = readOptionalInt(json['listener_id'], 'listener_id');
    if (id == null) return null;
    return EpicListenerInfo(
      id: id,
      walletHandle: readInt(json['handle'], 'handle'),
      address: readString(json['address'], 'address'),
    );
  }

  /// The listener's id. Ids are not reused within a process.
  final int id;

  /// The native handle of the wallet it listens for. It tells whether two
  /// listeners belong to the same open wallet, and nothing else.
  final int walletHandle;

  /// The address the listener is subscribed to, the one to give a sender:
  /// `<key>@<domain>`, with `:<port>` unless the port is 443.
  final String address;

  @override
  bool operator ==(Object other) =>
      other is EpicListenerInfo &&
      other.id == id &&
      other.walletHandle == walletHandle &&
      other.address == address;

  @override
  int get hashCode => Object.hash(id, walletHandle, address);

  @override
  String toString() => 'EpicListenerInfo(id: $id, address: $address)';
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

  /// True once the listener is gone. False when it is still stopping: it
  /// gives up a connection it is still setting up after half a minute at
  /// most, and it finishes the slate it is working on first, which can
  /// take minutes while it waits for a transaction to show in the node's
  /// pool. It stays registered then, and stopping it again waits again.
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
