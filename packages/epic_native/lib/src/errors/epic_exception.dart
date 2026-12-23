import 'dart:convert';

import '../internal/json_helpers.dart';

/// Base class of every error reported by the native EPIC library.
///
/// There is one subclass per error code in the epic-ffi contract. The class
/// is sealed, so a `switch` over
/// an [EpicException] is checked for completeness. A code this version of the
/// package does not know maps to [EpicUnknownException].
sealed class EpicException implements Exception {
  /// Creates an exception for the native error [code].
  const EpicException(this.code, this.message, [this.details]);

  /// Builds the exception for [code] from the native error JSON
  /// `{"code", "message", "details"}`.
  ///
  /// [code] wins over the `code` member of the JSON. A text that is not a
  /// JSON object becomes the message as it is.
  factory EpicException.fromJson(int code, String errorJson) {
    var message = errorJson;
    Map<String, Object?>? details;
    try {
      final Object? decoded = jsonDecode(errorJson);
      if (decoded is Map<String, Object?>) {
        final Object? text = decoded['message'];
        message = text is String ? text : errorJson;
        final Object? extra = decoded['details'];
        if (extra is Map<String, Object?>) details = extra;
      }
    } on FormatException {
      // Keep the raw text as the message.
    }
    return switch (code) {
      1 => EpicInvalidArgumentException._(code, message, details),
      2 => EpicInvalidUtf8Exception._(code, message, details),
      3 => EpicJsonException._(code, message, details),
      4 => EpicWalletNotFoundException._(code, message, details),
      5 => EpicInvalidPasswordException._(code, message, details),
      6 => EpicWalletExistsException._(code, message, details),
      7 => EpicInvalidHandleException._(code, message, details),
      8 => EpicLifecycleException._(code, message, details),
      9 => EpicNodeException._(code, message, details),
      10 => EpicInsufficientFundsException._(code, message, details),
      11 => EpicSlateException._(code, message, details),
      12 => EpicTransactionException._(code, message, details),
      13 => EpicNotFoundException._(code, message, details),
      14 => EpicCancelledException._(code, message, details),
      15 => EpicIoException._(code, message, details),
      16 => EpicInternalPanicException._(code, message, details),
      17 => EpicInternalException._(code, message, details),
      18 => EpicWalletBusyException._(code, message, details),
      19 => EpicHttpException._(code, message, details),
      20 => EpicNotSupportedException._(code, message, details),
      21 => EpicInvalidAddressException._(code, message, details),
      22 => EpicInvalidMnemonicException._(code, message, details),
      _ => EpicUnknownException._(code, message, details),
    };
  }

  /// The `EpicErrorCode` value reported by the native library.
  final int code;

  /// English text for logs. It is not stable, so do not parse it.
  final String message;

  /// Structured data for some codes, or null.
  final Map<String, Object?>? details;

  /// The `wallet_dir` entry of [details], if there is one.
  String? get _walletDir {
    final Object? value = details?['wallet_dir'];
    return value is String ? value : null;
  }

  /// The id of the slate the failed call was working on, if the library
  /// reports one in [details].
  ///
  /// A call can fail after the wallet recorded the transaction. This is the
  /// id to pass to `cancelTransaction` then. Null when the error carries
  /// none.
  String? get slateId {
    final Object? value = details?['slate_id'];
    return value is String ? value : null;
  }

  @override
  String toString() => '$runtimeType($code): $message';
}

/// Code 1: a NULL, out-of-range value, bad URL, or a handle for
/// another directory.
final class EpicInvalidArgumentException extends EpicException {
  const EpicInvalidArgumentException._(
    super.code,
    super.message,
    super.details,
  );
}

/// Code 2: a string argument was not valid UTF-8.
final class EpicInvalidUtf8Exception extends EpicException {
  const EpicInvalidUtf8Exception._(super.code, super.message, super.details);
}

/// Code 3: a JSON argument did not parse or missed a required key.
final class EpicJsonException extends EpicException {
  const EpicJsonException._(super.code, super.message, super.details);
}

/// Code 4: there is no wallet in the directory.
final class EpicWalletNotFoundException extends EpicException {
  const EpicWalletNotFoundException._(super.code, super.message, super.details);

  /// The wallet directory exactly as the caller gave it (the parent of
  /// `wallet_data`, not resolved), or null if the native library did not
  /// say. Unlike [EpicWalletBusyException.walletDir], it can be compared
  /// with the `walletDir` the call was made with.
  String? get walletDir => _walletDir;
}

/// Code 5: the password does not decrypt `wallet.seed`.
final class EpicInvalidPasswordException extends EpicException {
  const EpicInvalidPasswordException._(
    super.code,
    super.message,
    super.details,
  );
}

/// Code 6: the directory already holds a wallet.
final class EpicWalletExistsException extends EpicException {
  const EpicWalletExistsException._(super.code, super.message, super.details);

  /// The wallet directory exactly as the caller gave it (the parent of
  /// `wallet_data`, not resolved), or null if the native library did not
  /// say. Unlike [EpicWalletBusyException.walletDir], it can be compared
  /// with the `walletDir` the call was made with.
  String? get walletDir => _walletDir;
}

/// Code 7: the handle is 0, unknown or already closed.
final class EpicInvalidHandleException extends EpicException {
  const EpicInvalidHandleException._(super.code, super.message, super.details);
}

/// Code 8: another wallet open, close or seed failure.
final class EpicLifecycleException extends EpicException {
  const EpicLifecycleException._(super.code, super.message, super.details);
}

/// Code 9: the node could not be reached or gave an unusable answer.
final class EpicNodeException extends EpicException {
  const EpicNodeException._(super.code, super.message, super.details);
}

/// Code 10: not enough spendable funds.
final class EpicInsufficientFundsException extends EpicException {
  const EpicInsufficientFundsException._(
    super.code,
    super.message,
    super.details,
  );

  /// The amount the transaction needs, in base units, or null if the native
  /// library did not say or the value is not a non-negative integer (or
  /// integer string). Never throws.
  ///
  /// epic_native reports at most 2^63 - 1 here: a larger sum (an amount at
  /// the cap plus its fee) is given as that value.
  BigInt? get required => _amount('required');

  /// The amount that can be spent now, in base units, or null if the native
  /// library did not say or the value is not a non-negative integer (or
  /// integer string). Never throws.
  BigInt? get available => _amount('available');

  BigInt? _amount(String key) {
    try {
      return readBigInt(details?[key], key);
    } on FormatException {
      // Missing or malformed. A getter on an exception should not throw
      // while the caller is handling it.
      return null;
    }
  }
}

/// Code 11: a slate could not be parsed or has a version this wallet does
/// not take, or one that came over Epicbox could not be decrypted or
/// checked.
final class EpicSlateException extends EpicException {
  const EpicSlateException._(super.code, super.message, super.details);
}

/// Code 12: transaction building or bookkeeping failed.
final class EpicTransactionException extends EpicException {
  const EpicTransactionException._(super.code, super.message, super.details);
}

/// Code 13: the transaction does not exist.
final class EpicNotFoundException extends EpicException {
  const EpicNotFoundException._(super.code, super.message, super.details);
}

/// Code 14: an operation was cancelled. The native library of this version
/// does not report it.
final class EpicCancelledException extends EpicException {
  const EpicCancelledException._(super.code, super.message, super.details);
}

/// Code 15: a file system error.
final class EpicIoException extends EpicException {
  const EpicIoException._(super.code, super.message, super.details);
}

/// Code 16: the native library caught a Rust panic. The message holds the
/// panic text.
final class EpicInternalPanicException extends EpicException {
  const EpicInternalPanicException._(super.code, super.message, super.details);
}

/// Code 17: an unexpected internal error.
final class EpicInternalException extends EpicException {
  const EpicInternalException._(super.code, super.message, super.details);
}

/// Code 18: the wallet directory is held by an open wallet or one that is
/// still closing, a scan is already running on the wallet, or the one
/// Epicbox listener of the process is taken.
///
/// The package reports this error and never retries it. Whoever holds the
/// directory may be a long send or a scan, so a retry would mostly hide a
/// client that was never closed.
final class EpicWalletBusyException extends EpicException {
  const EpicWalletBusyException._(super.code, super.message, super.details);

  /// The canonical path of the busy `wallet_data` directory itself
  /// (`<walletDir>/wallet_data` with links and `.` or `..` resolved), or
  /// null if the native library did not say.
  ///
  /// This is not the directory the caller passed: it never equals
  /// `EpicWalletApi.walletDir`, and two different spellings of one
  /// wallet give the same value here. [EpicWalletNotFoundException.walletDir]
  /// and [EpicWalletExistsException.walletDir], by contrast, carry the
  /// directory as the caller gave it.
  String? get walletDir => _walletDir;

  /// True when the cause is a scan already running on the wallet, rather
  /// than an open wallet in the directory.
  bool get isScanInProgress => details?['reason'] == 'scan_in_progress';

  /// The id of the Epicbox listener that holds the one slot, when that is
  /// the cause. Stop it to start another.
  int? get listenerId {
    final Object? value = details?['listener_id'];
    return value is int ? value : null;
  }
}

/// Code 19: another wallet or the Epicbox relay could not be reached, or
/// the exchange with it did not complete.
final class EpicHttpException extends EpicException {
  const EpicHttpException._(super.code, super.message, super.details);
}

/// Code 20: the function is not implemented in this build.
final class EpicNotSupportedException extends EpicException {
  const EpicNotSupportedException._(super.code, super.message, super.details);
}

/// Code 21: not a valid Epicbox address or URL, or an address for another
/// network.
final class EpicInvalidAddressException extends EpicException {
  const EpicInvalidAddressException._(super.code, super.message, super.details);
}

/// Code 22: a bad word, checksum or length in a mnemonic.
final class EpicInvalidMnemonicException extends EpicException {
  const EpicInvalidMnemonicException._(
    super.code,
    super.message,
    super.details,
  );
}

/// A code this version of the package has no class for. Codes are only ever
/// appended, so this means the native library is newer than the Dart code.
final class EpicUnknownException extends EpicException {
  const EpicUnknownException._(super.code, super.message, super.details);
}
