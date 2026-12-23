import '../internal/json_helpers.dart';

/// What kind of destination a validated address is.
enum EpicAddressKind {
  /// An Epicbox address: a public key, with or without `epicbox://` and with
  /// or without `@` and a server.
  epicbox,

  /// An `http://` or `https://` URL of a listening wallet.
  http,

  /// A kind this version of the package does not know. The other fields
  /// are still read.
  unknown,
}

/// The result of validating an address for a network.
final class EpicAddressValidation {
  /// Creates a validation result.
  const EpicAddressValidation({
    required this.kind,
    required this.address,
    this.publicKey,
    this.domain,
    this.port,
  });

  /// Reads the native `epic_address_validate` document.
  factory EpicAddressValidation.fromJson(Map<String, Object?> json) {
    final kindName = readString(json['kind'], 'kind');
    final kind = EpicAddressKind.values.firstWhere(
      (k) => k.name == kindName,
      orElse: () => EpicAddressKind.unknown,
    );
    return EpicAddressValidation(
      kind: kind,
      address: readString(json['address'], 'address'),
      publicKey: readOptionalString(json['public_key'], 'public_key'),
      domain: readOptionalString(json['domain'], 'domain'),
      port: readOptionalInt(json['port'], 'port'),
    );
  }

  /// The kind of address that was given.
  final EpicAddressKind kind;

  /// The address in its full form. An Epicbox address is
  /// `<key>@<domain>`, with `:<port>` unless the port is 443, and without
  /// `epicbox://`. A URL is the base URL, which never ends in `/` or
  /// `/v2/foreign`.
  final String address;

  /// The public key of an Epicbox address, null for a URL.
  final String? publicKey;

  /// The server of an Epicbox address, null for a URL. An address written
  /// without one names `epicbox.epiccash.com`.
  final String? domain;

  /// The port of an Epicbox address that names one, null otherwise.
  final int? port;

  @override
  bool operator ==(Object other) =>
      other is EpicAddressValidation &&
      other.kind == kind &&
      other.address == address &&
      other.publicKey == publicKey &&
      other.domain == domain &&
      other.port == port;

  @override
  int get hashCode => Object.hash(kind, address, publicKey, domain, port);

  @override
  String toString() => 'EpicAddressValidation(${kind.name}, $address)';
}
