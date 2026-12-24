import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:epic_native/epic_native.dart';
import 'package:epic_native/testing.dart';
import 'package:path/path.dart' as p;
import 'package:test/test.dart';

import 'support.dart';

/// What a block pays its miner on the test chain.
final BigInt reward = BigInt.from(1457920000);

/// One EPIC.
final BigInt epic = BigInt.from(100000000);

/// The fee of a transaction with one input and two outputs.
final BigInt fee = BigInt.from(800000);

/// Alice and Bob on a fresh chain in a temporary directory, with blocks
/// mined to Alice. Coinbase maturity on this chain is 3, so with 5 blocks
/// the rewards of heights 1 and 2 are spendable at one confirmation.
class Wallets {
  Wallets(this.alice, this.bob, this._root);

  final EpicWalletClient alice;
  final EpicWalletClient bob;
  final Directory _root;

  /// One more wallet on the same chain.
  Future<EpicWalletClient> another(String id) => _wallet(_root, id);
}

Future<EpicWalletClient> _wallet(Directory root, String id) async {
  final dir = Directory(p.join(root.path, id))..createSync();
  final client = await EpicTestChain.createWallet(
    chainDir: p.join(root.path, 'chain'),
    walletDir: dir.path,
    clientId: id,
    password: 'pw',
  );
  addTearDown(client.close);
  return client;
}

Future<Wallets> setUpWallets({int blocks = 5}) async {
  final root = await makeTempDir('epic_chain_');
  Directory(p.join(root.path, 'chain')).createSync();
  final alice = await _wallet(root, 'alice');
  final bob = await _wallet(root, 'bob');
  if (blocks > 0) await EpicTestChain.mineBlocks(alice, blocks);
  return Wallets(alice, bob, root);
}

Future<EpicBalance> balanceOf(EpicWalletClient wallet, {bool refresh = true}) =>
    wallet.getBalance(refreshFromNode: refresh, minimumConfirmations: 1);

Future<EpicTxLogEntry> entryFor(
  EpicWalletClient wallet,
  String slateId, {
  bool refresh = false,
}) async {
  final list = await wallet.getTransactions(refreshFromNode: refresh);
  final matches = list.transactions.where((e) => e.slateId == slateId);
  expect(matches, hasLength(1), reason: 'entries for $slateId');
  return matches.single;
}

EpicSendArgs sendOf(BigInt amount, {String? message}) =>
    EpicSendArgs(amount: amount, minimumConfirmations: 1, message: message);

Map<String, Object?> jsonObject(String json) =>
    jsonDecode(json) as Map<String, Object?>;

/// The inputs, outputs or kernels of a slate's transaction.
List<Object?> bodyList(String slateJson, String key) {
  final tx = jsonObject(slateJson)['tx']! as Map<String, Object?>;
  final body = tx['body']! as Map<String, Object?>;
  return body[key]! as List<Object?>;
}

/// The commitments of a slate's outputs, in the slate's order.
List<String> outputCommits(String slateJson) => [
  for (final output in bodyList(slateJson, 'outputs'))
    (output! as Map<String, Object?>)['commit']! as String,
];

/// Waits until [condition] holds, for [timeout] at most.
Future<bool> waitUntil(
  bool Function() condition, {
  Duration timeout = const Duration(seconds: 120),
}) async {
  final clock = Stopwatch()..start();
  while (!condition()) {
    if (clock.elapsed >= timeout) return false;
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
  return true;
}

class _PostedSlate {
  _PostedSlate(this.id, this.toKey, this.from, this.message, this.signature);

  final int id;
  final String toKey;
  final String from;
  final String message;
  final String signature;
}

/// An Epicbox server for one test, on `ws://127.0.0.1:<port>`. As the real
/// one does, it opens every connection with a challenge, keeps a posted
/// slate for the key it is addressed to, hands it to a connection that
/// subscribed to that key, and forgets it when the wallet confirms it.
class EpicboxStandIn {
  EpicboxStandIn._(this._http);

  static const String _challenge =
      '7WUDtkSaKyGRUnQ22rE3QUXChV8DmA6NnunDYP4vheTpc';

  final HttpServer _http;
  final Map<WebSocket, String?> _subscribed = {};
  final Map<WebSocket, Set<int>> _handed = {};
  int _nextId = 0;

  /// Every request, in the order it arrived: its type and whom it is about.
  final List<String> requests = [];

  /// How many posted slates their recipient has not confirmed.
  int get pending => _pending.length;
  final List<_PostedSlate> _pending = [];

  /// Answer a posted slate with an error.
  bool refusePosts = false;

  /// Whether to reject the subscription while keeping the socket open.
  bool refuseSubscriptions = false;

  /// Leave the subscription pending, even though ClientDetails gets an Ok.
  bool holdSubscriptions = false;

  int get port => _http.port;

  /// This server, as a wallet is told about it.
  EpicboxServer get server =>
      EpicboxServer(domain: '127.0.0.1', port: port, secure: false);

  /// The address of [publicKey] on this server.
  String addressOf(String publicKey) => server.addressOf(publicKey);

  /// How many requests so far start with [prefix].
  int count(String prefix) =>
      requests.where((r) => r.startsWith(prefix)).length;

  static Future<EpicboxStandIn> start() async {
    final http = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final box = EpicboxStandIn._(http);
    http.listen((request) async {
      final socket = await WebSocketTransformer.upgrade(request);
      box._serve(socket);
    });
    addTearDown(box.close);
    return box;
  }

  Future<void> close() async {
    for (final socket in _subscribed.keys.toList()) {
      unawaited(socket.close());
    }
    await _http.close(force: true);
  }

  void _say(WebSocket socket, Map<String, Object?> message) {
    if (socket.readyState == WebSocket.open) socket.add(jsonEncode(message));
  }

  void _serve(WebSocket socket) {
    _subscribed[socket] = null;
    _handed[socket] = {};
    _say(socket, {'type': 'Challenge', 'str': _challenge});
    socket.listen(
      (data) {
        final r = jsonObject(data as String);
        switch (r['type']) {
          case 'ClientDetails':
            requests.add(
              'ClientDetails ${r['wallet_version']} ${r['wallet_mode']} '
              '${r['protocol_version']}',
            );
            _say(socket, {'type': 'Ok'});
          case 'Challenge':
            _say(socket, {'type': 'Challenge', 'str': _challenge});
          case 'Unsubscribe':
            requests.add('Unsubscribe ${r['address']}');
            _subscribed[socket] = null;
            _say(socket, {'type': 'Ok'});
          case 'Subscribe':
            expect(r['signature'], isNotEmpty);
            requests.add('Subscribe ${r['address']}');
            if (holdSubscriptions) break;
            if (refuseSubscriptions) {
              _say(socket, {
                'type': 'Error',
                'kind': 'InvalidRequest',
                'description': 'subscription refused',
              });
              return;
            }
            _subscribed[socket] = r['address']! as String;
            _say(socket, {'type': 'Ok'});
          case 'PostSlate':
            final from = r['from']! as String;
            final to = r['to']! as String;
            requests.add('PostSlate $from $to');
            if (refusePosts) {
              _say(socket, {
                'type': 'Error',
                'kind': 'InvalidRequest',
                'description': 'not today',
              });
            } else {
              _pending.add(
                _PostedSlate(
                  ++_nextId,
                  to.split('@').first,
                  from,
                  r['str']! as String,
                  r['signature']! as String,
                ),
              );
              _say(socket, {'type': 'Ok'});
            }
          case 'Made':
            final id = int.parse(r['epicboxmsgid']! as String);
            requests.add('Made ${r['address']} $id');
            _pending.removeWhere((posted) => posted.id == id);
            _say(socket, {'type': 'Ok'});
          default:
            fail('unexpected Epicbox request ${r['type']}');
        }
        _handOver();
      },
      onDone: () {
        _subscribed.remove(socket);
        _handed.remove(socket);
      },
      onError: (Object _) {},
    );
  }

  /// Gives every subscribed connection the slates that wait for its key.
  void _handOver() {
    for (final MapEntry(key: socket, value: key) in _subscribed.entries) {
      if (key == null) continue;
      final handed = _handed[socket]!;
      for (final posted in _pending) {
        if (posted.toKey != key || !handed.add(posted.id)) continue;
        _say(socket, {
          'type': 'Slate',
          'from': posted.from,
          'str': posted.message,
          'signature': posted.signature,
          'challenge': _challenge,
          'ver': '3.0.0',
          'epicboxmsgid': '${posted.id}',
        });
      }
    }
  }
}

/// How a [WalletPeer] answers.
enum PeerAnswer {
  /// Receives the slate with its wallet and returns the answer.
  receives,

  /// Answers `receive_tx` with an error, as a wallet that refuses does.
  refuses,

  /// Answers every request with HTTP 500 and no body.
  broken,
}

/// The foreign API of a listening wallet, as far as a send over HTTP uses
/// it: `check_version` and `receive_tx` on `/v2/foreign`.
class WalletPeer {
  WalletPeer._(this._http);

  final HttpServer _http;

  /// The methods asked for, in order.
  final List<String> asked = [];

  String get url => 'http://127.0.0.1:${_http.port}';

  static Future<WalletPeer> start(
    EpicWalletClient wallet,
    PeerAnswer answer,
  ) async {
    final http = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final peer = WalletPeer._(http);
    addTearDown(() => http.close(force: true));
    http.listen((request) async {
      final body = await utf8.decoder.bind(request).join();
      if (answer == PeerAnswer.broken) {
        request.response.statusCode = HttpStatus.internalServerError;
        await request.response.close();
        return;
      }
      expect(request.uri.path, '/v2/foreign');
      final call = jsonObject(body);
      final method = call['method']! as String;
      peer.asked.add(method);
      final Object? result;
      if (method == 'check_version') {
        result = {
          'Ok': {
            'foreign_api_version': 2,
            'supported_slate_versions': ['V3', 'V2'],
          },
        };
      } else if (method == 'receive_tx' && answer == PeerAnswer.refuses) {
        result = {
          'Err': {'GenericError': 'not today'},
        };
      } else if (method == 'receive_tx') {
        final params = call['params']! as List<Object?>;
        final received = await wallet.receive(jsonEncode(params.first));
        result = {'Ok': jsonDecode(received.slateJson)};
      } else {
        fail('unexpected foreign API method $method');
      }
      request.response
        ..headers.contentType = ContentType.json
        ..write(
          jsonEncode({'jsonrpc': '2.0', 'id': call['id'], 'result': result}),
        );
      await request.response.close();
    });
    return peer;
  }
}
