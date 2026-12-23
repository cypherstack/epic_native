import 'dart:async';

import 'package:epic/epic.dart';
import 'package:test/test.dart';

// App code written against the interfaces only, as a wallet integration
// would be: open the wallet, or create it when there is none, and report.
Future<String> openAndDescribe(
  EpicWalletBackend backend,
  EpicWalletConfig config,
) async {
  EpicWalletApi wallet;
  try {
    wallet = await backend.open(config: config, password: 'pw');
  } on EpicWalletNotFoundException {
    wallet = await backend.create(config: config, password: 'pw');
  }
  try {
    final address = await wallet.getAddress();
    final balance = await wallet.getBalance(refreshFromNode: false);
    return '${address.addressOn(EpicboxServer())} '
        '${formatEpic(balance.amountCurrentlySpendable)}';
  } finally {
    await wallet.close();
  }
}

final class _FakeBackend implements EpicWalletBackend {
  final Set<String> wallets = {};
  final List<String> calls = [];

  @override
  Future<EpicWalletApi> open({
    required EpicWalletConfig config,
    required String password,
  }) async {
    calls.add('open');
    if (!wallets.contains(config.walletDir)) {
      throw EpicException.fromJson(
        4,
        '{"code":4,"message":"no wallet","details":'
        '{"wallet_dir":"${config.walletDir}"}}',
      );
    }
    return _FakeWallet(config);
  }

  @override
  Future<EpicWalletApi> create({
    required EpicWalletConfig config,
    String? mnemonic,
    required String password,
  }) async {
    calls.add('create');
    wallets.add(config.walletDir);
    return _FakeWallet(config);
  }

  // The rest of the interface is not used by these tests.
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

final class _FakeWallet implements EpicWalletApi {
  _FakeWallet(EpicWalletConfig config)
    : walletDir = config.walletDir,
      network = config.network;

  @override
  final String walletDir;

  @override
  final EpicNetwork network;

  final StreamController<EpicWalletEvent> _events =
      StreamController<EpicWalletEvent>.broadcast();
  bool _closed = false;

  @override
  bool get isClosed => _closed;

  @override
  Stream<EpicWalletEvent> get events => _events.stream;

  void _ensureOpen() {
    if (_closed) throw StateError('closed');
  }

  @override
  Future<EpicAddressInfo> getAddress({int index = 0}) async {
    _ensureOpen();
    return EpicAddressInfo.fromJson({'public_key': 'fake', 'index': index});
  }

  @override
  Future<EpicBalance> getBalance({
    bool refreshFromNode = true,
    int minimumConfirmations = 10,
  }) async {
    _ensureOpen();
    return EpicBalance.fromJson({
      'last_confirmed_height': 7,
      'minimum_confirmations': minimumConfirmations,
      'total': 2500000000,
      'amount_awaiting_finalization': 0,
      'amount_awaiting_confirmation': 0,
      'amount_immature': 100000000,
      'amount_currently_spendable': 150000000,
      'amount_locked': 0,
      'refreshed_from_node': refreshFromNode,
    });
  }

  @override
  Future<EpicScanResult> scan({
    required int startHeight,
    required int blockCount,
  }) async {
    _ensureOpen();
    _events.add(
      EpicScanStarted(startHeight: startHeight, blockCount: blockCount),
    );
    final result = EpicScanResult.fromJson({
      'scanned_height': 7,
      'tip_height': 7,
    });
    _events.add(EpicScanFinished(result: result));
    return result;
  }

  @override
  Future<void> close() async {
    if (_closed) return;
    _closed = true;
    _events.add(const EpicWalletClosed());
    await _events.close();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  const config = EpicWalletConfig(
    walletDir: '/wallets/a',
    network: EpicNetwork.floonet,
    nodeUrl: 'http://127.0.0.1:1',
  );

  test('app code creates a missing wallet, then opens it', () async {
    final backend = _FakeBackend();
    expect(
      await openAndDescribe(backend, config),
      'fake@epicbox.epiccash.com 1.5',
    );
    expect(backend.calls, ['open', 'create']);

    expect(
      await openAndDescribe(backend, config),
      'fake@epicbox.epiccash.com 1.5',
    );
    expect(backend.calls, ['open', 'create', 'open']);
  });

  test('the not-found error carries the directory', () async {
    final backend = _FakeBackend();
    await expectLater(
      backend.open(config: config, password: 'pw'),
      throwsA(
        isA<EpicWalletNotFoundException>()
            .having((e) => e.code, 'code', 4)
            .having((e) => e.walletDir, 'walletDir', '/wallets/a'),
      ),
    );
  });

  test('events and close through the interface', () async {
    final EpicWalletApi wallet = _FakeWallet(config);
    final events = <EpicWalletEvent>[];
    final done = wallet.events.listen(events.add).asFuture<void>();

    final result = await wallet.scan(startHeight: 3, blockCount: 100);
    expect(result.scannedHeight, 7);
    await wallet.close();
    await done;

    expect(wallet.isClosed, isTrue);
    expect(events, [
      isA<EpicScanStarted>()
          .having((e) => e.startHeight, 'startHeight', 3)
          .having((e) => e.blockCount, 'blockCount', 100),
      isA<EpicScanFinished>().having((e) => e.result, 'result', result),
      isA<EpicWalletClosed>(),
    ]);
    expect(wallet.getAddress, throwsStateError);
  });
}
