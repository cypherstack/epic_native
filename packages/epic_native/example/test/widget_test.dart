import 'package:flutter_test/flutter_test.dart';
import 'package:epic_native/epic_native.dart';

// The app itself needs the native library, which `flutter test` does not
// load. integration_test/app_test.dart covers it on a real device.
void main() {
  test('epic_native re-exports the epic API', () {
    expect(EpicNetwork.floonet.value, 1);
    expect(formatEpic(BigInt.from(1500000000)), '1.5');
  });
}
