import 'package:epic/epic.dart';
import 'package:test/test.dart';

const String _alice = 'xmgEvZ4MCCGMJnRnNXKHBbHmSGWQchNr9uZpY5J1XXnsCjS7ZqLR';
const String _slateId = '2b1c7f2e-9d4a-4b8e-a3c5-0f6d1e2a3b4c';
const String _excess =
    '08a1b2c3d4e5f60718293a4b5c6d7e8f9011223344556677889900aabbccddeeff';
const String _senderKey =
    '0a1b2c3d4e5f60718293a4b5c6d7e8f9011223344556677889900aabbccddeef';

Map<String, Object?> _slateJson() => <String, Object?>{
  'slate_id': _slateId,
  'amount': 1000000000,
  'fee': 8000000,
  'commit_id': _excess,
  'slate_json': '{"id":"$_slateId"}',
};

Map<String, Object?> _entryJson() => <String, Object?>{
  'id': 7,
  'parent_key_id': '0200000000000000000000000000000000',
  'slate_id': _slateId,
  'type': 'TxSent',
  'address': 'epicbox://$_alice',
  'creation_ts': '2026-03-01T12:30:45.123456789Z',
  'confirmation_ts': '2026-03-01T12:45:00Z',
  'confirmed': true,
  'output_height': 6,
  'num_inputs': 1,
  'num_outputs': 1,
  'amount_credited': 1372952380,
  'amount_debited': 2380952380,
  'fee': 8000000,
  'ttl_cutoff_height': null,
  'messages': <Object?>[
    <String, Object?>{
      'id': '0',
      'public_key': _excess,
      'message': 'lunch',
      'message_sig': 'ab' * 64,
    },
    <String, Object?>{
      'id': '1',
      'public_key': _excess,
      'message': null,
      'message_sig': null,
    },
  ],
  'stored_tx': '$_slateId.epictx',
  'kernel_excess': _excess,
  'kernel_lookup_min_height': 4,
  'reverted_after_secs': null,
};

void main() {
  group('EpicTxType', () {
    test('parse every wire name and fall back to unknown', () {
      for (final type in EpicTxType.values) {
        expect(EpicTxType.parse(type.wireName), type);
      }
      expect(EpicTxType.parse('TxBurned'), EpicTxType.unknown);
      expect(EpicTxType.txSentCancelled.isCancelled, isTrue);
      expect(EpicTxType.txReceivedCancelled.isCancelled, isTrue);
      expect(EpicTxType.txSent.isCancelled, isFalse);
      expect(EpicTxType.txReverted.isCancelled, isFalse);
    });
  });

  group('EpicFeeEstimate', () {
    test('fromJson reads every field', () {
      final estimate = EpicFeeEstimate.fromJson({
        'fee': 8000000,
        'amount': 1000000000,
        'total': 2380952380,
      });
      expect(estimate.fee, BigInt.from(8000000));
      expect(estimate.amount, BigInt.from(1000000000));
      expect(estimate.total, BigInt.from(2380952380));
      expect(
        estimate,
        EpicFeeEstimate(
          fee: BigInt.from(8000000),
          amount: BigInt.from(1000000000),
          total: BigInt.from(2380952380),
        ),
      );
    });

    test('a missing field is a FormatException', () {
      expect(
        () => EpicFeeEstimate.fromJson({'fee': 1, 'amount': 2}),
        throwsFormatException,
      );
    });
  });

  group('EpicSlate', () {
    test('fromJson reads the slate document', () {
      final slate = EpicSlate.fromJson(_slateJson());
      expect(slate.slateId, _slateId);
      expect(slate.amount, BigInt.from(1000000000));
      expect(slate.fee, BigInt.from(8000000));
      expect(slate.commitId, _excess);
      expect(slate.slateJson, '{"id":"$_slateId"}');
      expect(EpicSlate.fromJson(_slateJson()), slate);
      expect(EpicSlate.fromJson(_slateJson()).hashCode, slate.hashCode);
    });

    test('a slate without an output has no commit id', () {
      final slate = EpicSlate.fromJson(_slateJson()..['commit_id'] = null);
      expect(slate.commitId, isNull);
      expect(slate, isNot(EpicSlate.fromJson(_slateJson())));
    });

    test('reads the largest amount the library writes', () {
      final slate = EpicSlate.fromJson(
        _slateJson()..['amount'] = 9223372036854775807,
      );
      expect(slate.amount, BigInt.parse('9223372036854775807'));
    });

    test('a wrong type is a FormatException', () {
      expect(
        () => EpicSlate.fromJson(_slateJson()..['slate_json'] = 5),
        throwsFormatException,
      );
    });
  });

  group('EpicFinalizeResult', () {
    test('fromJson reads the slate and whether it was posted', () {
      final posted = EpicFinalizeResult.fromJson(
        _slateJson()..['posted'] = true,
      );
      expect(posted.posted, isTrue);
      expect(posted.slate, EpicSlate.fromJson(_slateJson()));

      final held = EpicFinalizeResult.fromJson(_slateJson()..['posted'] = false);
      expect(held.posted, isFalse);
      expect(held, isNot(posted));
      expect(
        () => EpicFinalizeResult.fromJson(_slateJson()),
        throwsFormatException,
      );
    });
  });

  group('Slatepacks', () {
    test('EpicSlatepack.fromJson', () {
      final plain = EpicSlatepack.fromJson({
        'slatepack': 'BEGINSLATE_BIN. abc. ENDSLATE_BIN.',
        'is_encrypted': false,
      });
      expect(plain.armored, startsWith('BEGINSLATE_BIN.'));
      expect(plain.isEncrypted, isFalse);
      expect(
        plain,
        isNot(
          EpicSlatepack.fromJson({
            'slatepack': 'BEGINSLATE_BIN. abc. ENDSLATE_BIN.',
            'is_encrypted': true,
          }),
        ),
      );
    });

    test('EpicSlatepackContent.parse', () {
      for (final content in EpicSlatepackContent.values) {
        expect(EpicSlatepackContent.parse(content.wireName), content);
      }
      expect(
        EpicSlatepackContent.parse('SendMaybe'),
        EpicSlatepackContent.unknown,
      );
    });

    test('EpicSlatepackInfo reads an encrypted first slate', () {
      final json = <String, Object?>{
        'slate_id': _slateId,
        'amount': 1000000000,
        'fee': 8000000,
        'content': 'SendInitial',
        'sender': _senderKey,
        'recipient': 'ff' * 32,
        'is_encrypted': true,
        'slate_json': '{"id":"$_slateId"}',
      };
      final info = EpicSlatepackInfo.fromJson(json);
      expect(info.slateId, _slateId);
      expect(info.amount, BigInt.from(1000000000));
      expect(info.fee, BigInt.from(8000000));
      expect(info.content, EpicSlatepackContent.sendInitial);
      expect(info.sender, _senderKey);
      expect(info.recipient, 'ff' * 32);
      expect(info.isEncrypted, isTrue);
      expect(info.slateJson, '{"id":"$_slateId"}');
      expect(EpicSlatepackInfo.fromJson(Map.of(json)), info);
      expect(EpicSlatepackInfo.fromJson(Map.of(json)).hashCode, info.hashCode);
    });

    test('EpicSlatepackInfo reads a plain answer', () {
      final info = EpicSlatepackInfo.fromJson({
        'slate_id': _slateId,
        'amount': 0,
        'fee': 0,
        'content': 'SendResponse',
        'sender': null,
        'recipient': null,
        'is_encrypted': false,
        'slate_json': '{}',
      });
      expect(info.content, EpicSlatepackContent.sendResponse);
      expect(info.amount, BigInt.zero);
      expect(info.sender, isNull);
      expect(info.recipient, isNull);
    });
  });

  group('EpicTxLogEntry and EpicTxList', () {
    test('fromJson reads a confirmed send', () {
      final entry = EpicTxLogEntry.fromJson(_entryJson());
      expect(entry.id, 7);
      expect(entry.parentKeyId, '0200000000000000000000000000000000');
      expect(entry.slateId, _slateId);
      expect(entry.type, EpicTxType.txSent);
      expect(entry.address, 'epicbox://$_alice');
      expect(
        entry.creationTime,
        DateTime.utc(2026, 3, 1, 12, 30, 45, 123, 456),
      );
      expect(entry.creationTime.isUtc, isTrue);
      expect(entry.confirmationTime, DateTime.utc(2026, 3, 1, 12, 45));
      expect(entry.confirmed, isTrue);
      expect(entry.outputHeight, 6);
      expect(entry.amountCredited, BigInt.from(1372952380));
      expect(entry.amountDebited, BigInt.from(2380952380));
      expect(entry.netAmount, BigInt.from(-1008000000));
      expect(entry.fee, BigInt.from(8000000));
      expect(entry.ttlCutoffHeight, isNull);
      expect(entry.storedTx, '$_slateId.epictx');
      expect(entry.kernelExcess, _excess);
      expect(entry.kernelLookupMinHeight, 4);
      expect(entry.revertedAfterSecs, isNull);
      expect(entry.messages, hasLength(2));
      expect(entry.messages!.first.id, '0');
      expect(entry.messages!.first.message, 'lunch');
      expect(entry.messages!.first.messageSig, 'ab' * 64);
      expect(entry.messages!.last.message, isNull);
      expect(EpicTxLogEntry.fromJson(_entryJson()), entry);
      expect(EpicTxLogEntry.fromJson(_entryJson()).hashCode, entry.hashCode);
    });

    test('a participant id may be a number', () {
      final json = _entryJson()
        ..['messages'] = <Object?>[
          <String, Object?>{
            'id': 1,
            'public_key': _excess,
            'message': null,
            'message_sig': null,
          },
        ];
      expect(EpicTxLogEntry.fromJson(json).messages!.single.id, '1');
    });

    test('a coinbase entry has null optional fields', () {
      final json = _entryJson()
        ..['slate_id'] = null
        ..['type'] = 'ConfirmedCoinbase'
        ..['address'] = null
        ..['confirmation_ts'] = null
        ..['fee'] = null
        ..['messages'] = null
        ..['stored_tx'] = null
        ..['kernel_excess'] = null
        ..['kernel_lookup_min_height'] = null;
      final entry = EpicTxLogEntry.fromJson(json);
      expect(entry.slateId, isNull);
      expect(entry.type, EpicTxType.confirmedCoinbase);
      expect(entry.address, isNull);
      expect(entry.confirmationTime, isNull);
      expect(entry.fee, isNull);
      expect(entry.messages, isNull);
      expect(entry.storedTx, isNull);
      expect(entry, isNot(EpicTxLogEntry.fromJson(_entryJson())));
    });

    test('no messages and an empty list are different', () {
      final none = EpicTxLogEntry.fromJson(_entryJson()..['messages'] = null);
      final empty = EpicTxLogEntry.fromJson(
        _entryJson()..['messages'] = <Object?>[],
      );
      expect(none.messages, isNull);
      expect(empty.messages, isEmpty);
      expect(none, isNot(empty));
    });

    test('a bad timestamp is a FormatException', () {
      final json = _entryJson()..['creation_ts'] = 'yesterday';
      expect(() => EpicTxLogEntry.fromJson(json), throwsFormatException);
    });

    test('messages that are not a list are a FormatException', () {
      final json = _entryJson()..['messages'] = 'hello';
      expect(() => EpicTxLogEntry.fromJson(json), throwsFormatException);
    });

    test('EpicTxList reads the entries in order', () {
      final second = _entryJson()
        ..['id'] = 8
        ..['slate_id'] = '6f1c3e1a-0d4b-4c39-9b6e-6c1f6f0d2a11';
      final list = EpicTxList.fromJson({
        'refreshed_from_node': true,
        'txs': <Object?>[_entryJson(), second],
      });
      expect(list.refreshedFromNode, isTrue);
      expect(list.transactions.map((e) => e.id), [7, 8]);
      expect(list.bySlateId(_slateId)?.id, 7);
      expect(list.bySlateId('unknown'), isNull);
      expect(
        EpicTxList.fromJson({
          'refreshed_from_node': true,
          'txs': <Object?>[_entryJson(), second],
        }),
        list,
      );
      expect(
        () => EpicTxList.fromJson({'refreshed_from_node': false, 'txs': 'nope'}),
        throwsFormatException,
      );
    });
  });

  group('EpicSendArgs', () {
    test('defaults match args_json', () {
      expect(EpicSendArgs(amount: BigInt.from(1000000000)).toJson(), {
        'amount': 1000000000,
        'min_confirms': 10,
        'selection_strategy_is_all': false,
        'message': null,
      });
    });

    test('every option', () {
      final args = EpicSendArgs(
        amount: BigInt.from(5),
        minimumConfirmations: 1,
        selectionStrategyIsAll: true,
        message: 'lunch',
      );
      expect(args.toJson(), {
        'amount': 5,
        'min_confirms': 1,
        'selection_strategy_is_all': true,
        'message': 'lunch',
      });
    });

    test('an amount outside the native range is an ArgumentError', () {
      final tooBig = BigInt.one << 63;
      for (final bad in [BigInt.from(-1), tooBig, BigInt.one << 64]) {
        expect(() => EpicSendArgs(amount: bad).toJson(), throwsArgumentError);
      }
      expect(
        EpicSendArgs(amount: tooBig - BigInt.one).toJson()['amount'],
        9223372036854775807,
      );
    });

    test('negative confirmations are an ArgumentError', () {
      expect(
        () =>
            EpicSendArgs(amount: BigInt.one, minimumConfirmations: -1).toJson(),
        throwsArgumentError,
      );
    });

    test('equal arguments are equal', () {
      expect(EpicSendArgs(amount: BigInt.one), EpicSendArgs(amount: BigInt.one));
      expect(
        EpicSendArgs(amount: BigInt.one),
        isNot(EpicSendArgs(amount: BigInt.two)),
      );
      expect(
        EpicSendArgs(amount: BigInt.one, message: 'a'),
        isNot(EpicSendArgs(amount: BigInt.one, message: 'b')),
      );
      expect(
        EpicSendArgs(amount: BigInt.one).hashCode,
        EpicSendArgs(amount: BigInt.one).hashCode,
      );
    });
  });
}
