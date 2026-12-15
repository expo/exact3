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
3. Build Web and inspect the two mobile plans.

   ```sh
   exact build web --release --profile direct
   exact build ios --release --profile app-store --plan --json
   exact build android --release --profile play --plan --json
   ```

The [store worker](store.md) excludes world renderers. A simulation change needs
a new store binary. The [app guide](app.md) covers local checks for prepared
content updates, including the compatibility of saved game data.
