# Native JavaScript formats one half as 0.5%

**Open · P1 · JavaScript Intl**

Reviewed at `c8fd61b7eb`. LLP 1184 covers units and cross-host drift.

**Verification** Ran the same JavaScript formatting case in the Ibex carrier and Chromium.

Call `new Intl.NumberFormat("en-US", {style: "percent"}).format(0.5)` through `IbexEngine` with an `en-US` ICU postcard. The result was `0.5%`. Chromium returned `50%`. Percentages displayed by native apps are one hundredth of their intended value.

The catalogue converts the original value to a decimal and passes it unchanged to ICU’s percent formatter, which takes a magnitude already expressed in percent units. Apply the percent scaling before rounding. Include 0.5, a negative fraction and an explicit fractional-digit limit in a carrier-level parity test. [Number conversion and formatting](../js/intl/src/catalogue.rs#L223) · [Carrier percent style](../js/ibex/src/intl.rs#L232)
