# Compact number notation discards the requested currency or percent style

**Open · P2 · JavaScript Intl**

Reviewed at `c8fd61b7eb`. LLP 1184 covers dropped plumbing and closed vocabularies.

**Verification** Ran the two option combinations through Ibex and Chromium.

For `en-US`, format `1200` with `{style: "currency", currency: "USD", notation: "compact"}`. The carrier produced `1.2K`, while Chromium returned `$1.2K`. Formatting `12` with `{style: "percent", notation: "compact"}` yielded `12` in the carrier and `1.2K%` in Chromium.

The constructor reads both fields, then the compact branch selects a formatter before currency or percent handling runs. Style and notation are independent options. Represent both and exercise the combinations at the JavaScript entry point, including currency validation when compact notation is selected. [Constructor dispatch](../js/ibex/src/intl.rs#L222) · [Catalogue representation](../js/intl/src/catalogue.rs#L34)
