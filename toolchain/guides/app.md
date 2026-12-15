# Build an app and check a mobile update

Run these commands in the app directory. Setup checks host prerequisites.
It does not check signing identities or the availability of store exporters.

```sh
exact setup --check
exact fmt --check app.contract
exact check app.contract --json
exact verify
exact build web --release --profile direct
```

## Inspect mobile releases

```sh
exact build ios --release --profile app-store --plan --json
exact build android --release --profile play --plan --json
```

Exit zero means the plan completed. Read `result.state` and `result.blockers`.
Without a prepared input these plans are `blocked`. Follow the
[store guide](store.md) to prepare a module or archive, export locally
and review optional service handoffs. Development stamping still uses
the matching iOS host pack.

## Check one pair of updates

Use this workflow when a release operator has supplied all of the following.

- `delivery.json` contains the exact bootstrap from the intended iOS or Android
  build. Verify its provenance separately.
- `prior/update.json` contains signed recovery metadata. For a first update
  use a signed snapshot of the embedded generation.
- `next/manifest.json` contains the proposed bundle manifest. Each generation
  has its own `blobs/<sha256>` files, including the bytes indexed as
  `evolution.json` in its manifest.

```sh
exact push --check --bootstrap delivery.json --recovery prior/update.json \
  --candidate next/manifest.json --json
```

Save `result.comparison` as `comparison`. Give the external release signer the
exact manifest identified by `result.manifest_sha256` and `result.manifest_bytes`.
The signer assigns a new sequence and returns signed update metadata in
`next/update.json`. The CLI does not issue signatures.

```sh
exact push --stage --bootstrap delivery.json --recovery prior/update.json \
  --candidate next/update.json --expect "$comparison" --out stage --json
```

Use a fresh directory under an existing parent. Check the release identities
and the file receipts. The local result contains `stage/candidate.json` and
verified blobs. Neither command changes a live origin, verifies that a device
runs the named predecessor or tests recovery on hardware. See LLP 1209.002.000.
