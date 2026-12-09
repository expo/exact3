use crate::harness::{Probe, Seed};

pub const PROBES: &[Probe] = &[
    Probe {
        name: "media-audio",
        dir: "media",
        slices: &["audio"],
        swift: "media-audio.swift",
        support: &[],
        rust_core: None,
        checks: 21,
    },
    Probe {
        name: "media-camera",
        dir: "media",
        slices: &["camera"],
        swift: "media-camera.swift",
        support: &[],
        rust_core: None,
        checks: 5,
    },
    Probe {
        name: "notifications",
        dir: "notifications",
        slices: &["local"],
        swift: "notifications.swift",
        support: &[],
        rust_core: None,
        checks: 18,
    },
    Probe {
        name: "background",
        dir: "background",
        slices: &["sync"],
        swift: "background.swift",
        support: &[],
        rust_core: None,
        checks: 22,
    },
    Probe {
        name: "photos",
        dir: "photos",
        slices: &["picker"],
        swift: "photos.swift",
        support: &[],
        rust_core: None,
        checks: 13,
    },
];

pub const SEEDS: &[Seed] = &[
    // Releasing one holder deactivates the audio session another session still holds.
    Seed {
        tag: "media-shared-holder",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "guard set.remove(holder) != nil, set.isEmpty else { return }",
            "guard set.remove(holder) != nil else { return }",
        )],
        message: "releasing one holder deactivated the audio session another still holds",
    },
    // A recorder's single-`moov` file is reported as fragmented.
    Seed {
        tag: "media-fragmented",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "let fragmented = file.map { topLevelBoxes(of: $0).contains(\"moof\") } ?? false",
            "let fragmented = true",
        )],
        message: "an MPEG-4 recording claimed fragmented MP4 framing",
    },
    // A failed start leaves the session marked as recording.
    Seed {
        tag: "media-rollback",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "        let shouldRelease = lock.withLock { st -> Bool in\n          st.recording = false\n",
            "        let shouldRelease = lock.withLock { st -> Bool in\n",
        )],
        message: "a failed start left the session recording",
    },
    // A `destroy()` during activation does not stop the start reaching the recorder.
    Seed {
        tag: "media-activation-fence",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "        try lock.withLock { st in\n          guard !st.destroyed else {",
            "        try lock.withLock { st in\n          guard true else {",
        )],
        message: "a start destroy() overtook during activation reached the recorder",
    },
    // A session made without a coordinator counts its own holders.
    Seed {
        tag: "media-process-coordinator",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "audioSessions: ExactMediaAudioSessions = .process,",
            "audioSessions: ExactMediaAudioSessions = ExactMediaAudioSessions(),",
        )],
        message: "a session made without a coordinator does not share the process's",
    },
    // The reported length is not bounded.
    Seed {
        tag: "media-duration-bound",
        probe: "media-audio",
        dir: "media",
        file: "ExactMedia.swift",
        edits: &[(
            "durationMs: min(Self.maxRecordingDurationMs, elapsedMs),",
            "durationMs: elapsedMs,",
        )],
        message: "a recording longer than the bound reported",
    },
    Seed {
        tag: "media-camera-foreground",
        probe: "media-camera",
        dir: "media",
        file: "ExactMediaCamera.swift",
        edits: &[(
            "guard context.foreground else {",
            "guard context.foreground || context.owner > 0 else {",
        )],
        message: "a background capture was attempted",
    },
    Seed {
        tag: "media-camera-destroyed",
        probe: "media-camera",
        dir: "media",
        file: "ExactMediaCamera.swift",
        edits: &[("    if destroyed {\n", "    if destroyed, packageId.isEmpty {\n")],
        message: "a destroyed camera session captured",
    },
    // Teardown returns before a post that passed its check is swept.
    Seed {
        tag: "notifications-destroy-fence",
        probe: "notifications",
        dir: "notifications",
        file: "ExactNotifications.swift",
        edits: &[("      await self.postsDrained()\n", "")],
        message: "destroy() returned while a checked post was still to come",
    },
    // A post that lands after teardown stays in the center.
    Seed {
        tag: "notifications-post-sweep",
        probe: "notifications",
        dir: "notifications",
        file: "ExactNotifications.swift",
        edits: &[(
            "    if destroyedMeanwhile {\n      targetCenter.removePendingNotificationRequests(withIdentifiers: [scopedId])\n",
            "    if destroyedMeanwhile {\n",
        )],
        message: "a post that passed its check outlived destroy",
    },
    Seed {
        tag: "notifications-host-allowlist",
        probe: "notifications",
        dir: "notifications",
        file: "ExactNotifications.swift",
        edits: &[(
            "  if !allowedHosts.isEmpty, !allowedHosts.contains(host) {",
            "  if allowedHosts.isEmpty, !allowedHosts.contains(host) {",
        )],
        message: "a tap URL outside the host allowlist was accepted",
    },
    Seed {
        tag: "notifications-stale-context",
        probe: "notifications",
        dir: "notifications",
        file: "ExactNotifications.swift",
        edits: &[(
            "    guard context.sessionId == sessionId, context.generation == generation else {\n      throw ModuleCallError.staleLease(leaseId: context.requestId)\n    }\n    if reminder.id.isEmpty",
            "    if reminder.id.isEmpty",
        )],
        message: "a call from another session's context was accepted",
    },
    // A wake's claim ignores the persisted registration and drains after sign-out.
    Seed {
        tag: "background-unchecked",
        probe: "background",
        dir: "background",
        file: "ExactBackground.swift",
        edits: &[(
            "guard live(), (try? store.load(taskId: taskId)) == registration else",
            "guard live() else",
        )],
        message: "a wake drained after sign-out",
    },
    // A failed submit leaves the replacement on record.
    Seed {
        tag: "background-restore",
        probe: "background",
        dir: "background",
        file: "ExactBackground.swift",
        edits: &[("        if let prior {\n", "        if let prior, prior.token.isEmpty {\n")],
        message: "a failed replacement took the task from its first owner",
    },
    // Teardown deletes a registration another session has since taken.
    Seed {
        tag: "background-other-session",
        probe: "background",
        dir: "background",
        file: "ExactBackground.swift",
        edits: &[(
            "guard persisted?.token == token else {",
            "guard persisted != nil || token.isEmpty else {",
        )],
        message: "teardown deleted another session's registration",
    },
    // Unregister gives up ownership before its delete succeeds.
    Seed {
        tag: "background-early-drop",
        probe: "background",
        dir: "background",
        file: "ExactBackground.swift",
        edits: &[(
            "      let existed = try store.load(taskId: taskId) != nil\n",
            "      lock.withLock { _ = ownedTokens.removeValue(forKey: taskId) }\n      let existed = try store.load(taskId: taskId) != nil\n",
        )],
        message: "a failed unregister dropped ownership",
    },
    // Teardown cancels the OS request only once the delete succeeds.
    Seed {
        tag: "background-late-cancel",
        probe: "background",
        dir: "background",
        file: "ExactBackground.swift",
        edits: &[(
            "        scheduler.cancel(taskRequestWithIdentifier: id)\n        if (try? store.remove(taskId: id)) != nil {\n          settled.append(id)\n",
            "        if (try? store.remove(taskId: id)) != nil {\n          scheduler.cancel(taskRequestWithIdentifier: id)\n          settled.append(id)\n",
        )],
        message: "teardown did not cancel the OS request",
    },
    Seed {
        tag: "photos-busy",
        probe: "photos",
        dir: "photos",
        file: "ExactPhotos.swift",
        edits: &[(
            "      if state.active != nil {\n        throw ModuleCallError.busy(resource: \"picker-sheet\")\n      }\n",
            "",
        )],
        message: "a second pick while one is pending was accepted",
    },
    Seed {
        tag: "photos-destroy-settles",
        probe: "photos",
        dir: "photos",
        file: "ExactPhotos.swift",
        edits: &[(
            "      let claimed = state.active.flatMap { state.claimLocked($0) }",
            "      let claimed: ClaimedPick? = nil",
        )],
        message: "destroy() left a pending pick unsettled",
    },
    Seed {
        tag: "photos-user-activation",
        probe: "photos",
        dir: "photos",
        file: "ExactPhotos.swift",
        edits: &[(
            "    guard context.userActivation, context.foreground else {",
            "    guard context.foreground else {",
        )],
        message: "a pick without user activation was accepted",
    },
    Seed {
        tag: "photos-staging",
        probe: "photos",
        dir: "photos",
        file: "ExactPhotos.swift",
        edits: &[("    try? FileManager.default.removeItem(at: stagingDir)\n", "")],
        message: "destroy left the staging directory",
    },
];
