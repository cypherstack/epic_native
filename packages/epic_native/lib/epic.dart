/// The shared EPIC wallet API: the [EpicWalletApi] and [EpicWalletBackend]
/// interfaces, models, exceptions, units and events.
///
/// Import `epic_native.dart` in applications to use this API with the native
/// backend.
library;

export 'src/errors/epic_exception.dart';
export 'src/models/epic_address_info.dart';
export 'src/models/epic_address_validation.dart';
export 'src/models/epic_balance.dart';
export 'src/models/epic_chain_tip.dart';
export 'src/models/epic_fee_estimate.dart';
export 'src/models/epic_finalize_result.dart';
export 'src/models/epic_listener.dart';
export 'src/models/epic_mnemonic_validation.dart';
export 'src/models/epic_network.dart';
export 'src/models/epic_node_info.dart';
export 'src/models/epic_scan_result.dart';
export 'src/models/epic_send_args.dart';
export 'src/models/epic_slate.dart';
export 'src/models/epic_tx_list.dart';
export 'src/models/epic_tx_log_entry.dart';
export 'src/models/epic_units.dart';
export 'src/models/epic_wallet_config.dart';
export 'src/models/epicbox_server.dart';
export 'src/wallet/epic_wallet_api.dart';
export 'src/wallet/epic_wallet_backend.dart';
export 'src/wallet/epic_wallet_event.dart';
