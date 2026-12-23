// flutter_libepiccash's native library, called the way its Dart code calls it.
// tool/legacy_fixture.dart writes the fixtures of test/fixtures with it, and
// test/legacy_interop_test.dart pays between it and this package.
import 'dart:convert';
import 'dart:ffi';

import 'package:ffi/ffi.dart';

typedef _Str = Pointer<Utf8>;

/// A loaded `libepic_cash_wallet` of flutter_libepiccash. Its functions take
/// and return C strings; a wallet is the string its open call returns, and it
/// stays open until the process ends.
///
/// The library keeps epic_core's chain type at its default, mainnet, whatever
/// `chain` its config names. On a private chain that only shows in the
/// maturity of a coinbase, which these wallets never hold.
final class LegacyEpic {
  /// Loads the library at [path].
  LegacyEpic(String path) : _lib = DynamicLibrary.open(path);

  final DynamicLibrary _lib;

  /// Calls [name] with [args]. The library frees what it returns only when
  /// asked, and this class does not ask. Throws a [StateError] with the
  /// answer when it is one of the library's error texts.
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
      case 6:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str)
            >(name)(a[0], a[1], a[2], a[3], a[4], a[5]);
      case 8:
        result = _lib
            .lookupFunction<
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str, _Str, _Str),
              _Str Function(_Str, _Str, _Str, _Str, _Str, _Str, _Str, _Str)
            >(name)(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]);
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
    'api_listen_port': 3415,
    'api_listen_interface': '127.0.0.1',
  });

  /// The Epicbox config JSON Stack Wallet passes.
  static String epicboxConfig({
    String domain = 'epicbox.epiccash.com',
    int port = 443,
    bool unsecure = false,
  }) => jsonEncode({
    'epicbox_domain': domain,
    'epicbox_port': port,
    'epicbox_protocol_unsecure': unsecure,
    'epicbox_address_index': 0,
  });

  /// A new recovery phrase.
  String newMnemonic() => call('get_mnemonic');

  /// Creates the wallet of [config] and opens it.
  String createWallet(String config, String mnemonic, String password) {
    call('wallet_init', [config, mnemonic, password, 'wallet']);
    return openWallet(config, password);
  }

  /// Opens the wallet of [config].
  String openWallet(String config, String password) =>
      call('rust_open_wallet', [config, password]);

  /// The wallet's Epicbox address at [index] on the server of
  /// [epicboxConfig]: `<key>@<domain>`.
  String address(String wallet, {int index = 0, String? epicboxConfig}) => call(
    'rust_get_wallet_address',
    [wallet, '$index', epicboxConfig ?? LegacyEpic.epicboxConfig()],
  );

  /// The transaction log, as the library's JSON.
  List<Map<String, Object?>> transactions(
    String wallet, {
    required bool refresh,
  }) =>
      (jsonDecode(call('rust_txs_get', [wallet, refresh ? '1' : '0'])) as List)
          .cast<Map<String, Object?>>();

  /// The balances, as the library's JSON.
  Map<String, Object?> balances(
    String wallet, {
    required bool refresh,
    required int minimumConfirmations,
  }) => jsonDecode(
    call('rust_wallet_balances', [
      wallet,
      refresh ? '1' : '0',
      '$minimumConfirmations',
    ]),
  ) as Map<String, Object?>;

  /// The slate of a `[slate, message]` answer, as JSON text.
  static String _slateOf(String answer) =>
      (jsonDecode(answer) as List).first as String;

  /// The slate of a create answer: `[inner, message]`, where `inner` is the
  /// JSON text of `[log entries, slate]`, both JSON text again.
  static String _createdSlateOf(String answer) =>
      (jsonDecode(_slateOf(answer)) as List)[1] as String;

  /// Starts a send of [amount] base units as a slate and returns it.
  String createSlate(
    String wallet, {
    required int amount,
    String note = '',
    int minimumConfirmations = 1,
  }) => _createdSlateOf(
    call('rust_create_tx', [
      wallet,
      '$amount',
      '',
      '0',
      epicboxConfig(),
      '$minimumConfirmations',
      note,
      '1',
    ]),
  );

  /// Sends [amount] base units to the Epicbox [address] over the server of
  /// [epicboxConfig] and returns the posted slate.
  String sendEpicbox(
    String wallet, {
    required int amount,
    required String address,
    required String epicboxConfig,
    String note = '',
    int minimumConfirmations = 1,
  }) => _createdSlateOf(
    call('rust_create_tx', [
      wallet,
      '$amount',
      address,
      '0',
      epicboxConfig,
      '$minimumConfirmations',
      note,
      '0',
    ]),
  );

  /// Receives the payment [slateJson] starts and returns the answer.
  String receive(String wallet, String slateJson) =>
      _slateOf(call('rust_tx_receive', [wallet, slateJson]));

  /// Finalizes and broadcasts with the answer in [slateJson].
  String finalize(String wallet, String slateJson) =>
      _slateOf(call('rust_tx_finalize', [wallet, slateJson]));

  /// Sends [amount] base units to the wallet listening at [url].
  String sendHttp(
    String wallet, {
    required int amount,
    required String url,
    String message = '',
    int minimumConfirmations = 1,
  }) => call('rust_tx_send_http', [
    wallet,
    '0',
    '$minimumConfirmations',
    message,
    '$amount',
    url,
  ]);

  /// Cancels the transaction with [slateId].
  void cancel(String wallet, String slateId) =>
      call('rust_tx_cancel', [wallet, slateId]);

  /// Starts the wallet's Epicbox listener on the server of [epicboxConfig].
  /// It runs until the process ends.
  void startListener(String wallet, String epicboxConfig) {
    final a = [wallet.toNativeUtf8(), epicboxConfig.toNativeUtf8()];
    _lib.lookupFunction<
      Pointer<Void> Function(_Str, _Str),
      Pointer<Void> Function(_Str, _Str)
    >('rust_epicbox_listener_start')(a[0], a[1]);
    a.forEach(calloc.free);
  }
}
