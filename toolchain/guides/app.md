# App Starter Guide (LLP 1209.002 D4)

Zero repository checkout and zero user-managed Rust installation required.

1. Check your host readiness across Web, iOS, and Android:
   ```sh
   exact setup --check
   ```
2. Format and check your Contract source and TypeScript logic:
   ```sh
   exact fmt --check app.contract
   exact check app.contract --json
   ```
3. Verify your app on hostless and Web scopes:
   ```sh
   exact verify
   ```
4. Build signed release artifacts and sidecar debug-symbol archives:
   ```sh
   exact build web --release --profile direct
   exact build ios --release --profile app-store
   exact build android --release --profile play
   ```
5. Publish an E4-checked OTA update and symbolicate any field fault offline:
   ```sh
   exact push --profile app-store
   exact symbolicate fault.json --symbols exact-symbols.json
   ```
