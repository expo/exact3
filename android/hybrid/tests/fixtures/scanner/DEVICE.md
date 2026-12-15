# Android scanner trial

LLP 1172.008.003 D5 and D7. Copy this fixture outside the checkout and
place the Maven Central artifact `com.google.zxing:core:3.5.3` under
`modules/counter/android/core-3.5.3.jar`. Its SHA-256 is
`8d8064c1636fdaef7189dd9055c7d59950a8940a12f2293956446ec3c109fd82`.
Use the hybrid release build with the TypeScript build tools installed.
Start in landscape to exercise rotation.

The adapter draws a synthetic QR bitmap in an ordinary ImageButton and
a separate SurfaceView. ZXing generates and decodes the bitmap. No camera,
private images or camera permission are needed.

## Signed arm64 trials on 2026-12-14

Both the Pixel 5 on API 34 and Pixel 10a on API 36 showed these results.
The tests used injected taps and swipes, screenshots, the Android
accessibility hierarchy and a cancellation count from the app process.

| Interaction | Observed on both devices |
| --- | --- |
| Tap the ordinary QR through the blue translucent mask | One changed event for ordinary. The two TypeScript calls to packages exporting read produced `TS Shop SHOP-42`. |
| Drag the widget into the parent scroll | One ACTION_CANCEL. The second QR moved under the fixed painted controls. |
| Tap the separate QR through the mask | One changed event for separate. |
| Tap Bump over each widget | Count increased once and Events remained unchanged. |
| Open Sheet and tap over the underlying QR | Zero widget events. Only Sheet and Done appeared as accessible content. Back restored the main view. |
| Rotate | The highlight command emitted one event and the two widgets survived the transition to portrait. |
| Live | The stream published two ordered values before the terminal value Finished. The host test checks each intermediate value, repeated sequence rejection and cancellation. |
| Fail | Group opacity made the separate surface unavailable. A single unsupportedPlacement event arrived. The slot exposed a clickable View unavailable. Retry button. Bump still worked. |
| Restore opacity with Fail, then tap Retry | The QR returned in the same slot. Its next tap emitted one separate event. |

The direct Contract build used for the mask, scroll and modal checks had
SHA-256 `a0b18710d6b2fdf25fe2cdeb216fa50426dc470c33dcd99fff64ea111fdd4f5e`.
The two-package TypeScript build added rotation, streaming and recovery
to the trial. Its APK measured 9,396,822 bytes and had SHA-256
`27470ad31d270d3ab382af4ccfe59cf55cbe79dc706bd5b9f55d82bf0974632e`.

The Shop release exposed Enter item code and Search. Submitting `abc42`
through the keyboard populated the main search query with `ABC42`.
The product endpoint was unavailable during this run.

The first run reported full accessibility bounds for a partially visible
widget. The JVM regression replays that geometry and now limits the
accessible rectangle to the visible strip. A subsequent API 36 emulator
run exposed the clipped ordinary widget from y=411 to y=749, matching the
visible area. The camera trial below used a synthetic feed.

## TalkBack on API 36

In the emulator, enable TalkBack and use touch exploration and double
taps on the signed V1 scanner from the replacement trial. Touching the
ordinary QR widget focused it. Double-tap produced event 1 with
`ordinary`. Swiping right focused the separate surface. Double-tap
produced event 2 with `separate`. Opening the sheet, exploring over
the covered surface, then activating Done left the count at two and
returned focus to Sheet. In the camera fixture, activating Start moved
focus to the system permission prompt. These emulator checks cover focus and
actions. The phone measurements below cover touch exploration and playback.

## Shop, Frame and TalkBack on API 37

On 2026-12-15 a signed test APK mounted the Android providers for Shop
and Frame in an isolated arm64 emulator with both cameras disabled.
These checks exercised the providers separately from the full apps.
The [canvas accessibility probe](../../assistive/README.md) also passed.

- Shop's keyboard search action submitted `abc42` and the Kotlin service
  returned `ABC42`. With TalkBack enabled, an injected touch focused Search.
  A double tap submitted `jkt-12` and the service returned `JKT-12`.
- Frame captured its sample with the grid enabled. Tapping the sun in
  the captured image returned `#FF4F27`. Retake restored the sample.

Shop uses recorded replies for `https://shop.example/api`. In the separate
[Android session test](../../apps.rs),
`shop_item_code_opens_the_product_returned_by_search` sends the input event,
checks the argument to `normalize` and supplies the `ABC42` reply. It advances
the search timer, checks the outgoing query and opens the Hearthline Jacket
from the first page of results.

### Clipped TalkBack focus

A separate signed test mounted a 540 × 300 pixel button in
`ExactNativeViewHost` and exposed only the bottom 60 pixels. Clipping the
pixels and accessibility node alone left a 300 pixel focus outline.
With the parent sized to the visible strip, the TalkBack outline and
Android's accessibility tree agreed. Both spanned y=1682 to y=1742,
expanded to y=1442 to y=1742 on a double tap and returned to the strip
on the next double tap.

The scanner's `SurfaceView` passed the same sequence on API 37. It delivered
one `separate` event per double tap and kept the same 540 × 300 surface
through both clip changes.

## Pixel 5 and Pixel 10a on 2026-12-15

The Pixel 5 ran API 34 and the Pixel 10a ran API 36. Both ran signed
arm64 builds. Frame and Shop used the host development profile.

In Frame, grant camera access once and tap the live preview away from
the center. Camera2 reported a metering region and `FOCUSED_LOCKED` on
both phones. The shutter opened the color picker and disconnected the
camera. Retake restored the preview. Pressing Home during the three-second
timer and returning after the deadline reopened the live camera without
a capture. Leaving Frame in front for the whole countdown opened the color
picker. The test used camera state and accessible controls. It did not
measure image sharpness or export a photo.

In Shop, the native item field submitted `jkt-12` from the keyboard.
The search request carried `JKT-12`. Selecting Hearthline Jacket sent
`hearthline-jacket` and showed Add to cart at $123.58. A loopback server
replayed `home.json`, `search-1.json` and `product-hearthline.json` from
`apps/shop/data`. This covers the service and the view in the same app.
The trial omitted product images and checkout.

The scanner test mounted the ordinary QR image button and the separate
surface in turn. With TalkBack enabled, Android's virtual touchscreen
explored the exposed strip and sent two double taps. Each double tap delivered
one event to the mounted widget. The green outline in screenshots matched
the accessible bounds throughout. The widget stayed 540 × 300 pixels.

| Phone | Initial vertical bounds | After one double tap | After two |
| --- | --- | --- | --- |
| Pixel 5 | 1818–1878 | 1578–1878 | 1818–1878 |
| Pixel 10a | 1682–1742 | 1442–1742 | 1682–1742 |

Android reported unmuted accessibility playback from the text-to-speech
engine on both phones. Listening for wording and pronunciation and
checking gestures by hand remain separate checks.

## Presentation checks

On an isolated API 36 emulator, the signed native-views-demo launched
the system document picker from the Open button. Back returned Cancelled.
A variant requested the camera permission before the picker, with the
permission declared in the module manifest and approved in app.json.
Choosing Don’t allow returned Denied. Android still reported the grant
as false. This denial test opened no image or camera.

## Camera2 and ZXing on API 36

The [camera scanner](../camera-scanner) uses Android Camera2, a separate
SurfaceView and a 640 × 480 YUV ImageReader. Put the same pinned ZXing
JAR in `modules/camera/android/` of a disposable fixture copy. Build a
signed hybrid arm64 release. Use an isolated read-only emulator with
`-camera-front none -camera-back imagefile:<path-to-PNG>`. The PNG lives
outside the app. For the tested emulator, draw a black ZXing QRCodeWriter
symbol for `EXACT-CAM-924` at 320 × 320 with its top-left corner at
(20, 80) on a white 640 × 480 canvas. The preview uses a portrait frame.

On 2026-12-14 the signed APK measured 6,717,978 bytes. Its SHA-256 was
`f5cdba090ebf5abf49cfacd52402bef8b158fd4b04e0bd700b9bc91a79895fc6`.
Android verified its v3 signature. The manifest requested CAMERA. The QR
payload was absent from the DEX.

| Action | Observed |
| --- | --- |
| Start, deny access | Camera access required. Zero scans. |
| Start, allow only this time | Preview and one scan of the supplied code. |
| Tab, then DPAD_CENTER | Scan QR code again gained focus and produced scan 2. |
| Sheet, tap over preview, Back | Only Done appeared in the accessibility hierarchy. The scan count stayed at 2. |
| Home and resume | Camera service disconnected and reconnected the client. Scan 3 arrived. |
| Stop and Start | The accessible widget disappeared and the camera client disconnected. Remount produced scan 4. |

With both emulator cameras disabled, the first build reported No camera
and left an inactive preview. The fixture now unmounts the preview on
failure. A second signed release with SHA-256
`d7d200a263f8bd9bb83ee33d9885003c67b7259eedf7ce0e6b106b866a5d78f5`
showed No camera and zero scans. Both the screenshot and the accessible
tree confirmed that the preview was gone. Start remained available.

## Sizing and independent calls

The signed native-views-demo APK measured 6,341,146 bytes on API 36.
With no authored height, the widget reported 120 dp on mount and 140 dp
on Bump. Its accessible height changed from 315 to 368 pixels at density
2.625. Bump moved down 52 pixels. Load remained at one.

A calls-only variant without a native widget measured 6,148,634 bytes.
It omitted the native view and measurement JNI exports.
It returned Hello Shop and Finished, opened the document picker and
returned Cancelled on Back. The [calls fixture](../native-calls-demo)
splits the read and stream controls to test each lease independently.

## Signed replacement on Pixel 10a

The phone trial used a disposable package with no camera permission.
Two builds of this scanner differed by a version label in the Kotlin
read operation. Each read incremented an app-private preference. Both
APKs measured 9,396,822 bytes. On API 36, Tab focused Ordinary QR then
Separate QR. DPAD_CENTER on each emitted one changed event and returned
V1 #1 and V1 #2. Replacing the signed APK with `adb install -r` returned
V2 #3. Force-stop and relaunch returned V2 #4. Reinstalling the original
APK returned V1 #5. The package was removed after the test. This used
the same version code throughout. System version downgrades and store
rollbacks remain untested.
