# Web recording reports fragmented MP4 for WebM and for an absent recorder

**Status:** Open  
**Systems:** Web media recording  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1172.008.000 §3.5  
**Reviewed revision:** `027b6d105` (general review)

The Chrome recorder created by [the web audio adapter](../modules/packages/media/web/audio.mjs) returned a final Blob with base media type `audio/webm`. The adapter returned `fragmentedMp4: true`. With a microphone stream and no usable `MediaRecorder` constructor, start and stop both resolved and returned the same success flag without creating any recorder.

At lines 123–136 construction is conditional and no format is requested. At lines 185–188 the output flag is hard-coded. Applications using the advertised result cannot tell whether any media was recorded or which format it contains. [The existing web test](../modules/packages/media/web/media.test.mjs) asserts the constant against a recorder double.

Refuse an unavailable recorder before acquiring the stream. Select and verify a supported recording format consistent with the package contract, or report the actual format when alternatives are allowed. Cover a WebM-producing recorder and a missing constructor alongside the MP4 case.
