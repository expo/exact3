# A healthy staged release reports a failed resume after backgrounding

**Open · P1 · delivery**

Reviewed at `c8fd61b7eb`. LLP 1184 covers implicit state machines and halfway failure.

**Verification** Ran the staged-release fixture on Linux.

Stage and activate a release using the fixture in `delivery/tests/host.rs`. Relaunch, call `mark_first_pixel(1000)`, `mark_healthy(31000)`, and `suspend()`. All three succeed. The first `resume()` returns `BootStage`, the second returns `StaleRelease`, and `open_asset` already reads the staged asset. A healthy app should resume successfully with its crash marker disarmed.

`mark_healthy` closes the boot attempt. On resume the host consumes the suspension and installs the generation, then asks for a crash marker for that closed attempt. The caller sees a failure after the host has already changed state. Preserve the closed stage across suspension and add this sequence beside the existing demotion/resume test. [Boot stages](../delivery/src/boot.rs#L305) · [Healthy transition](../delivery/src/boot.rs#L445) · [Host resume](../delivery/src/host.rs#L374)
