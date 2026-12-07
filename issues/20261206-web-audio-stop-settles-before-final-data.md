# Web audio stop reports success before the final chunk is counted

**Status:** Open  
**Systems:** Web media recording  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1172.008.000 §3.5  
**Reviewed revision:** `027b6d105` (general review)

With a 16-byte capture limit, record a synthetic audio track in Chrome for 250 ms and await `stopAudioRecording()`. The call succeeded when the recorder had delivered zero bytes. Its subsequent final `dataavailable` event delivered 3,194 bytes. The result should have been `PayloadTooLarge`.

[The audio adapter](../modules/packages/media/web/audio.mjs) calls `recorder.start()` without a timeslice at line 133. Stop calls `MediaRecorder.stop()` at line 167 and tests the session-wide `totalBytes` at line 179 before the browser dispatches the final chunk. The handler at line 125 also outlives the recording. In a second probe, stopping A, starting B and then delivering A's last 17 bytes made a zero-byte B fail the 16-byte limit.

Own counters and completion handlers per recording. Settle stop after its final data and stop events, and enforce the capture budget while capture is active. Test browser-ordered events and immediate restart, checking the verdict for each recording independently.
