# Game Starter Guide (LLP 1209.002 D3/D4)

Compiles authored Rust game crates via the lazily fetched, signed managed Rust compiler pack against prebuilt game engine libraries (`LLP 1183.008.007`), adding zero bytes to non-game apps (`P9`).

1. Verify host setup (no user-managed Rust required):
   ```sh
   exact setup --check
   ```
2. Check HUD Contract source and run deterministic verification:
   ```sh
   exact check app.contract --json
   exact verify
   ```
3. Build release game bundles for Web, iOS, and Android with E10 content-addressed asset packs:
   ```sh
   exact build web --release --profile direct
   exact build ios --release --profile app-store
   exact build android --release --profile play
   ```
4. Publish HUD/data/E10-asset OTA updates (compiled Rust simulation changes ship as store binaries under `LLP 1172.014` E2):
   ```sh
   exact push --profile app-store
   ```
