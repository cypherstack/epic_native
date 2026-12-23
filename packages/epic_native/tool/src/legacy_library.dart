// flutter_libepic's native library, called the way its Dart code calls it.
// tool/legacy_fixture.dart writes the fixtures of test/fixtures with it, and
// test/legacy_interop_test.dart pays between it and this package.
import 'dart:convert';
import 'dart:ffi';

import 'package:ffi/ffi.dart';

typedef _Str = Pointer<Utf8>;

/// A loaded `libepic_wallet` of flutter_libepic. Its functions take and
/// return C strings; a wallet is the string its open call returns, and it
/// stays open until the process ends.
final class LegacyEpic {
  /// Loads the library at [path].
  LegacyEpic(String path) : _lib = DynamicLibrary.open(path);

  final DynamicLibrary _lib;

  /// Calls [name] with [args]. The library never frees what it returns, and
  /// neither does this class. Throws a [StateError] with the answer when
  /// flutter_libepic's own test calls it an error.
  String call(String name, [List<String> args = const []]) {
    final a = [for (final arg in args) arg.toNativeUtf8()];
    final _Str result;
    switch (a.length) {
      case 0:
        result = _lib.lookupFunction<_Str Function(), _Str Function()>(name)();
      case 1:
        result = _lib.lookupFunction<_Str Function(_Str), _Str Function(_Str)>(
          name,
        )(a[0]);
      case 2:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str),
              _Str Function(_Str, _Str)
            >(name)(a[0], a[1]);
      case 3:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str)
            >(name)(a[0], a[1], a[2]);
      case 4:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str, _Str)
            >(name)(a[0], a[1], a[2], a[3]);
      case 5:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str, _Str, _Str)
            >(name)(a[0], a[1], a[2], a[3], a[4]);
      case 6:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str)
            >(name)(a[0], a[1], a[2], a[3], a[4], a[5]);
      default:
        throw ArgumentError('$name: ${a.length} arguments');
    }
    a.forEach(calloc.free);
    final text = result.toDartString();
    if (RegExp(
      r'^error(?:\s|:|$)',
      caseSensitive: false,
    ).hasMatch(text.trimLeft())) {
      throw StateError('$name: $text');
    }
    return text;
  }

  /// The config JSON Stack Wallet passes, with [chain] where it writes
  /// `mainnet`.
  static String config({
    required String walletDir,
    required String nodeUrl,
    required String chain,
  }) => jsonEncode({
    'wallet_dir': walletDir,
    'check_node_api_http_addr': nodeUrl,
    'chain': chain,
    'account': 'default',
  });

  /// A new recovery phrase.
  String newMnemonic() => call('epic_get_mnemonic');

  /// Creates the wallet of [config] and opens it.
  String createWallet(String config, String mnemonic, String password) {
    call('epic_wallet_init', [config, mnemonic, password, 'wallet']);
    return call('epic_rust_open_wallet', [config, password]);
  }

  /// The wallet's Epicbox address.
  String address(String wallet) =>
      call('epic_rust_get_wallet_address', [wallet, '0']);

  /// The transaction log, as the library's JSON.
  List<Map<String, Object?>> transactions(
    String wallet, {
    required bool refresh,
  }) => (jsonDecode(
    call('epic_rust_txs_get', [wallet, refresh ? '1' : '0']),
  ) as List).cast<Map<String, Object?>>();

  /// The balances, as the library's JSON: EPIC in doubles.
  Map<String, Object?> balances(
    String wallet, {
    required bool refresh,
    required int minimumConfirmations,
  }) => jsonDecode(
    call('epic_rust_wallet_balances', [
      wallet,
      refresh ? '1' : '0',
      '$minimumConfirmations',
    ]),
  ) as Map<String, Object?>;

  /// The slate JSON inside [slatepack].
  String decodeSlatepack(String wallet, String slatepack) =>
      (jsonDecode(
            call('epic_rust_decode_slatepack_enhanced', [
              wallet,
              slatepack.trim(),
            ]),
          ) as Map<String, Object?>)['slate_json']!
          as String;

  /// [slateJson] as a Slatepack that is not encrypted.
  String encodeSlatepack(String wallet, String slateJson) =>
      call('epic_rust_encode_slatepack_enhanced', [wallet, slateJson, '']);

  /// Receives the payment a pasted Slatepack starts, the way Stack Wallet
  /// does: decode, receive, encode the answer. Returns the answer.
  String receiveSlatepack(String wallet, String slatepack) {
    final received = jsonDecode(
      call('epic_rust_tx_receive', [wallet, decodeSlatepack(wallet, slatepack)]),
    ) as List;
    final pair = jsonDecode(received[0] as String) as List;
    return encodeSlatepack(wallet, pair[1] as String);
  }

  /// Starts a send of [amount] base units and returns its first slate as JSON.
  String initSend(
    String wallet, {
    required int amount,
    String message = '',
    int minimumConfirmations = 1,
  }) => call('epic_rust_tx_init', [
    wallet,
    '0',
    '$minimumConfirmations',
    message,
    '$amount',
  ]);

  /// Finalizes and broadcasts with the answer in [slatepack].
  void finalizeSlatepack(String wallet, String slatepack) => call(
    'epic_rust_tx_finalize',
    [wallet, decodeSlatepack(wallet, slatepack)],
  );

  /// Sends [amount] base units to the wallet listening at [url].
  void sendHttp(
    String wallet, {
    required int amount,
    required String url,
    String message = '',
    int minimumConfirmations = 1,
  }) => call('epic_rust_tx_send_http', [
    wallet,
    '0',
    '$minimumConfirmations',
    message,
    '$amount',
    url,
  ]);

  /// Cancels the transaction with [slateId].
  void cancel(String wallet, String slateId) =>
      call('epic_rust_tx_cancel', [wallet, slateId]);
}
