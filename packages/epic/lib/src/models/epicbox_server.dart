/// An Epicbox server: where a wallet's listener subscribes to its address
/// and where a send posts its slate.
final class EpicboxServer {
  /// Names a server. With every argument left out it is the public one,
  /// `epicbox.epiccash.com` over `wss://` on port 443.
  ///
  /// Throws [ArgumentError] unless [port] is null or between 1 and 65535.
  EpicboxServer({this.domain, this.port, this.secure = true}) {
    final port = this.port;
    if (port != null && (port < 1 || port > 0xFFFF)) {
      throw ArgumentError.value(port, 'port', 'not between 1 and 65535');
    }
  }

  /// The domain epic-wallet uses when none is named.
  static const String defaultDomain = 'epicbox.epiccash.com';

  /// The host name, without a scheme, port or path. Null for
  /// [defaultDomain].
  final String? domain;

  /// The port. Null for the default of the scheme: 443 when [secure], 80
  /// otherwise.
  final int? port;

  /// True for `wss://`, false for `ws://`.
  final bool secure;

  /// The host name the connection goes to.
  String get effectiveDomain {
    final domain = this.domain?.trim();
    return domain == null || domain.isEmpty ? defaultDomain : domain;
  }

  /// The port the connection goes to.
  int get effectivePort => port ?? (secure ? 443 : 80);

  /// The Epicbox address of [publicKey] on this server, as epic-wallet
  /// writes it: `<key>@<domain>`, with `:<port>` unless the port is 443.
  String addressOf(String publicKey) {
    final port = effectivePort;
    return port == 443
        ? '$publicKey@$effectiveDomain'
        : '$publicKey@$effectiveDomain:$port';
  }

  @override
  bool operator ==(Object other) =>
      other is EpicboxServer &&
      other.domain == domain &&
      other.port == port &&
      other.secure == secure;

  @override
  int get hashCode => Object.hash(domain, port, secure);

  @override
  String toString() =>
      'EpicboxServer(${secure ? 'wss' : 'ws'}://$effectiveDomain:$effectivePort)';
}
