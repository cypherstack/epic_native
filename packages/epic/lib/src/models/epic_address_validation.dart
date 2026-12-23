import '../internal/json_helpers.dart';

/// What kind of destination a validated address is.
enum EpicAddressKind {
  /// An Epicbox address: a public key, with or without `epicbox://` and with
  /// or without `@` and a relay.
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
    );
  }

  /// The kind of address that was given.
  final EpicAddressKind kind;

  /// The address in its full form. An Epicbox address starts with
  /// `epicbox://` and keeps its relay if it named one. A URL is the base
  /// URL, which never ends in `/` or `/v2/foreign`.
  final String address;

  /// The public key of an Epicbox address, null for a URL.
  final String? publicKey;

  @override
  bool operator ==(Object other) =>
      other is EpicAddressValidation &&
      other.kind == kind &&
      other.address == address &&
      other.publicKey == publicKey;

  @override
  int get hashCode => Object.hash(kind, address, publicKey);

  @override
  String toString() => 'EpicAddressValidation(${kind.name}, $address)';
}
