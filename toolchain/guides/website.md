# Website Starter Guide (LLP 1209.002 D4)

Builds on every Beta developer host (`aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`) with zero platform SDK.

1. Check host setup:
   ```sh
   exact setup --check
   ```
2. Check Contract routes and formatting:
   ```sh
   exact fmt --check app.contract
   exact check app.contract --json
   ```
3. Run verification and build a reproducible strict-CSP Web release bundle:
   ```sh
   exact verify
   exact build web --release --profile direct
   ```
