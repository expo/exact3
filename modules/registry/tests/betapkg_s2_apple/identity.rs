use crate::harness::{Probe, Seed};

pub const PROBES: &[Probe] = &[
    Probe {
        name: "oauth",
        dir: "oauth",
        slices: &["protocol"],
        swift: "oauth.swift",
        support: &["IdentitySupport.swift"],
        rust_core: None,
        checks: 16,
    },
    Probe {
        name: "sign-in-google",
        dir: "sign-in",
        slices: &["google"],
        swift: "sign-in-google.swift",
        support: &["IdentitySupport.swift"],
        rust_core: None,
        checks: 15,
    },
    Probe {
        name: "sign-in-apple",
        dir: "sign-in",
        slices: &["apple"],
        swift: "sign-in-apple.swift",
        support: &["IdentitySupport.swift"],
        rust_core: None,
        checks: 10,
    },
    Probe {
        name: "auth-session",
        dir: "auth-session",
        slices: &["core"],
        swift: "auth-session.swift",
        support: &["IdentitySupport.swift"],
        rust_core: None,
        checks: 15,
    },
    Probe {
        name: "local-auth",
        dir: "local-auth",
        slices: &["core"],
        swift: "local-auth.swift",
        support: &["IdentitySupport.swift"],
        rust_core: None,
        checks: 10,
    },
];

pub const SEEDS: &[Seed] = &[
    // LocalAuthentication shows one prompt per device, and the runner runs seeds four at a
    // time: the two local-auth seeds sit in different batches.
    Seed {
        tag: "local-auth-busy",
        probe: "local-auth",
        dir: "local-auth",
        file: "ExactLocalAuth.swift",
        edits: &[(
            "        if st.inFlight {\n          contextBox.context.invalidate()\n          throw ModuleCallError.busy(resource: \"prompt\")\n        }\n",
            "",
        )],
        message: "a second prompt while one is in flight was not refused",
    },
    Seed {
        tag: "oauth-verifier-length",
        probe: "oauth",
        dir: "oauth",
        file: "ExactOAuth.swift",
        edits: &[(
            "guard (43...128).contains(bytes.count) else {",
            "guard (1...128).contains(bytes.count) else {",
        )],
        message: "a verifier shorter than 43 characters was accepted",
    },
    // The returned state is not compared with the one sent.
    Seed {
        tag: "oauth-state",
        probe: "oauth",
        dir: "oauth",
        file: "ExactOAuth.swift",
        edits: &[(
            "guard Self.constantTimeEqual(returnedState, state) else {",
            "guard !returnedState.isEmpty else {",
        )],
        message: "a sign-in whose state differed was accepted",
    },
    // Each refresh starts its own exchange.
    Seed {
        tag: "oauth-single-flight",
        probe: "oauth",
        dir: "oauth",
        file: "ExactOAuth.swift",
        edits: &[(
            "      if let existing = st.inFlightRefresh {\n        return existing\n      }\n",
            "",
        )],
        message: "two concurrent refreshes made two exchanges",
    },
    // destroy() marks the session but leaves the prompt's context valid.
    Seed {
        tag: "local-auth-destroy-invalidates",
        probe: "local-auth",
        dir: "local-auth",
        file: "ExactLocalAuth.swift",
        edits: &[("      ctx?.context.invalidate()\n    #else", "      _ = ctx\n    #else")],
        message: "a prompt in flight outlived destroy()",
    },
    Seed {
        tag: "local-auth-cancel-invalidates",
        probe: "local-auth",
        dir: "local-auth",
        file: "ExactLocalAuth.swift",
        edits: &[(
            "        } onCancel: {\n          contextBox.context.invalidate()\n        }\n",
            "        } onCancel: {\n        }\n",
        )],
        message: "a cancelled prompt task outlived its cancellation",
    },
    Seed {
        tag: "local-auth-cancelled-after-success",
        probe: "local-auth",
        dir: "local-auth",
        file: "ExactLocalAuth.swift",
        edits: &[(
            "        if Task.isCancelled {\n          throw ModuleCallError.custom(code: \"UserCancelled\", message: \"authentication cancelled\")\n        }\n        return passed\n",
            "        return passed\n",
        )],
        message: "a cancelled prompt whose evaluation then succeeded gave true",
    },
    // An evaluation that succeeded as destroy() ran answers true to a destroyed session.
    Seed {
        tag: "local-auth-destroyed-after-success",
        probe: "local-auth",
        dir: "local-auth",
        file: "ExactLocalAuth.swift",
        edits: &[("        try ensureAlive()\n        if Task.isCancelled {\n", "        if Task.isCancelled {\n")],
        message: "a prompt whose evaluation succeeded after destroy() gave true",
    },
    // A refresh commits although a sign-out advanced the epoch while it was in flight.
    Seed {
        tag: "oauth-refresh-fence",
        probe: "oauth",
        dir: "oauth",
        file: "ExactOAuth.swift",
        edits: &[(
            "guard s.authEpoch == capturedEpoch && s.activeRefreshFlightId == flightId else {",
            "guard s.authEpoch >= capturedEpoch else {",
        )],
        message: "a refresh that outlived a sign-out was accepted",
    },
    // destroy() cancels the presenter's task but nothing ends the wait for it.
    Seed {
        tag: "google-destroy-wait",
        probe: "sign-in-google",
        dir: "sign-in",
        file: "ExactSignInGoogle.swift",
        edits: &[("    pending?.cancel()\n    endWait?()\n", "    pending?.cancel()\n    _ = endWait\n")],
        message: "a sign-in the provider never answered outlived destroy()",
    },
    // The returned token's nonce claim is not checked.
    Seed {
        tag: "google-nonce-claim",
        probe: "sign-in-google",
        dir: "sign-in",
        file: "ExactSignInGoogle.swift",
        edits: &[(
            "    try Self.verifyJwtNonce(\n      identityToken: credential.identityToken,",
            "    _ = try? Self.verifyJwtNonce(\n      identityToken: credential.identityToken,",
        )],
        message: "a token bound to another nonce was accepted",
    },
    // The presenter is given the raw nonce.
    Seed {
        tag: "google-raw-nonce",
        probe: "sign-in-google",
        dir: "sign-in",
        file: "ExactSignInGoogle.swift",
        edits: &[(
            "          hashedNonce: hashedNonce,\n          requestId: reqId",
            "          hashedNonce: args.nonce,\n          requestId: reqId",
        )],
        message: "the presenter was not given the hashed nonce",
    },
    // A second sign-in presents beside the first.
    Seed {
        tag: "google-busy",
        probe: "sign-in-google",
        dir: "sign-in",
        file: "ExactSignInGoogle.swift",
        edits: &[(
            "      if st.inFlight {\n        throw ModuleCallError.busy(resource: \"google-sheet\")\n      }\n",
            "",
        )],
        message: "a second sign-in while one is presented was not refused as busy",
    },
    Seed {
        tag: "apple-user-activation",
        probe: "sign-in-apple",
        dir: "sign-in",
        file: "ExactSignIn.swift",
        edits: &[(
            "    guard context.userActivation || context.origin == .userGesture else {",
            "    guard context.foreground else {",
        )],
        message: "a sign-in without user activation was presented",
    },
    // A finished request leaves the session marked in flight.
    Seed {
        tag: "apple-in-flight",
        probe: "sign-in-apple",
        dir: "sign-in",
        file: "ExactSignIn.swift",
        edits: &[(
            "      defer {\n        lock.withLock { st in\n          st.inFlight = false\n          st.activeCoordinator = nil\n        }\n      }\n",
            "",
        )],
        message: "a sign-in after a failed one gave",
    },
    // A revocation the app recorded is not consulted.
    Seed {
        tag: "apple-revocation",
        probe: "sign-in-apple",
        dir: "sign-in",
        file: "ExactSignIn.swift",
        edits: &[(
            "    let fenced = lock.withLock { $0.revokedUsers.contains(args.userId) }",
            "    let fenced = lock.withLock { $0.revokedUsers.contains(args.userId + \" \") }",
        )],
        message: "a revoked user was not reported revoked",
    },
    Seed {
        tag: "apple-nonce-length",
        probe: "sign-in-apple",
        dir: "sign-in",
        file: "ExactSignIn.swift",
        edits: &[(
            "guard (16...256).contains(bytes.count) else {",
            "guard (1...256).contains(bytes.count) else {",
        )],
        message: "a nonce shorter than 16 bytes was accepted",
    },
    // `URLComponents` keeps an IPv6 literal's brackets, so `::1` never matches.
    Seed {
        tag: "auth-session-ipv6-loopback",
        probe: "auth-session",
        dir: "auth-session",
        file: "ExactAuthSession.swift",
        edits: &[(
            "      let host = components.host?.lowercased().trimmingCharacters(\n        in: CharacterSet(charactersIn: \"[]\")),",
            "      let host = components.host?.lowercased(),",
        )],
        message: "an https or loopback http auth URL was refused",
    },
    Seed {
        tag: "auth-session-userinfo",
        probe: "auth-session",
        dir: "auth-session",
        file: "ExactAuthSession.swift",
        edits: &[("      components.user == nil,\n      components.password == nil,\n", "")],
        message: "an auth URL with userinfo was accepted",
    },
    Seed {
        tag: "auth-session-state",
        probe: "auth-session",
        dir: "auth-session",
        file: "ExactAuthSession.swift",
        edits: &[("      actualState == expectedState\n", "      !actualState.isEmpty\n")],
        message: "a redirect with another or no state was accepted",
    },
    // A loopback callback on any path matches its grant.
    Seed {
        tag: "auth-session-loopback-path",
        probe: "auth-session",
        dir: "auth-session",
        file: "ExactAuthSession.swift",
        edits: &[(
            "return cbPath == grantPath || (grantPath.isEmpty && cbPath == \"/\")",
            "return cbPath.hasPrefix(\"/\")",
        )],
        message: "a callback outside its grant was accepted",
    },
    // A sheet that fails does not clear the in-flight mark.
    Seed {
        tag: "auth-session-failed-start",
        probe: "auth-session",
        dir: "auth-session",
        file: "ExactAuthSession.swift",
        edits: &[
            ("          self?.clearInFlight()\n          if let returned {", "          _ = self\n          if let returned {"),
            ("        if !webSession.start() {\n          clearInFlight()\n", "        if !webSession.start() {\n"),
        ],
        message: "a failed start left the session busy",
    },
];
