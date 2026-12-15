# Frame

Frame is an iOS camera and color picker. Take a picture, tap a color and copy its hex value. Retake discards the picture. The app keeps the visible crop in memory and never writes to the photo library or sends the image over the network.

## Try it

From a checkout with Xcode and the simulator SDK, start an iPhone simulator. Run these commands at the repository root.

```sh
cargo run -p exact-apple-tool --bin exact-apple-tool -- build simulator core development --app "$PWD/apps/frame/app.contract"
bundle=target/skelios/simulator-frame-core-development/Hello.app
xcrun simctl install booted "$bundle"
xcrun simctl launch booted "$(plutil -extract CFBundleIdentifier raw "$bundle/Info.plist")"
```

The simulator opens a sample scene. Turn on **Grid** and **3 sec**, press the shutter and tap the center of the orange sun. Copy the color and paste it into a text field. Expect `#FF4F27`. Choose **Retake** to try again.

To exercise a provider edit, change the sun color in `modules/camera/ios/Sample.swift` and repeat the build and launch. On a compiler with job caching the development host can reuse its object while the new provider changes the scene.

On a phone, **Enable camera** requests access to the rear camera. Tap the live preview to focus. **Try sample** works without access. Check that a countdown stops when the app leaves the foreground and that the previous shot stays hidden in the app switcher.

## How it fits together

- `app.contract` owns the controls, selection and clipboard action.
- `app.json` selects the local package and the shared clipboard writer. It declares the camera purpose and grants.
- `modules/camera/module.contract` declares a permission request, the preview view, its events and its commands.
- `modules/camera/ios` implements the provider with AVFoundation. The mounted view owns the capture session. It ignores a late result after an interruption or unmount.
