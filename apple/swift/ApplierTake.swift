import UIKit

extension SessionView {
  @inline(__always)
  func fieldCompletionAcknowledged<T>(_ accepted: T) {}
  @inline(__always)
  func fieldCompletionDidRun<T>(_ session: T, reported: Bool? = nil) {}

  #if RESIDENT
    func takeOpening(_ attempt: OpenPresentation) {
      guard acknowledgement == nil else {
        attempt.finish(.refused("present the previous frame before opening a URL"))
        return
      }
      let earlierError = sessionError()
      if !earlierError.isEmpty { refuse(earlierError) }
      nextOpenFrame = attempt
      take()
    }
  #endif

  func take() {
    #if VIEWPORT && DEVELOPMENT
      operationWork["viewport-takes", default: 0] += 1
    #endif
    #if FIELD && DEVELOPMENT
      worked("publication-attempt", 0)
    #endif
    attachAcceptanceSuites()
    #if RESIDENT
      guard hostStarted else { return }
      // A closed session refuses the opening; a take held by an acknowledgement keeps it.
      if acknowledgement == nil, session == nil {
        nextOpenFrame?.finish(.refused(sessionError()))
        nextOpenFrame = nil
      }
    #endif
    #if CLOCK
      wake.rearm(self)
    #endif
    guard acknowledgement == nil, let session = session else { return }
    #if RESIDENT
      let opening = nextOpenFrame
      nextOpenFrame = nil
      opening?.attempts += 1
    #endif
    fieldCompletionDidRun(session)
    #if CANVAS
      let taken = exact_canvas_take(session)
    #else
      let taken = exact_session_take(session)
    #endif
    #if FIELD
      let queuedEdits = fieldEditsQueued(session)
    #endif
    guard let raw = taken else {
      let error = sessionError()
      if !error.isEmpty { refuse(error) }
      #if RESIDENT
        #if CANVAS && IMAGES
          if let opening, error.isEmpty, exact_canvas_waiting_on_mount(session) {
            nextOpenFrame = opening
            exerciseDeferredCanvasOpen()
            return
          }
        #endif
        opening?.finish(error.isEmpty ? .presented : .refused(error))
      #endif
      if error.isEmpty { syncTestIdentifiers(session) }
      #if FIELD
        settleFields(queuedEdits)
        if error.isEmpty { fieldCompletionInputsDrained(postedRuns) }
      #endif
      if error.isEmpty { drainWorldPosts() }
      return
    }
    #if CANVAS
      let canvasFrame = CanvasFrame(raw)
      var revision = Revision(canvasFrame)
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      defer { CATransaction.commit() }
    #else
      var revision = Revision(raw)
    #endif
    #if DEVELOPMENT
      if revision.header.whole == 0
        && ["wrong-base", "drops-refusal", "accepts-wrong-base", "keeps-failure"].contains(seed)
      {
        revision = Revision(exact_revision_wrong_base(revision.raw)!)
      }
    #endif
    seedCanvasRevision(&revision)
    #if DIALOG_COMMANDS && DEVELOPMENT
      let earlyDialogAck: Bool
      if seeded("presents-dialog-before-apply"), revision.header.whole == 0 {
        let h = revision.header
        var ack = ExactSceneAcknowledgement(
          session: h.session,
          revision: h.revision,
          generation: h.generation
        )
        earlyDialogAck = dialogues.acknowledge(session, &ack)
      } else {
        earlyDialogAck = false
      }
    #endif
    do {
      try loadVectorsIfNeeded()
      #if CANVAS
        if canvasFrame.drawingOnly, let snapshot {
          guard exact_canvas_apply_drawing(session, snapshot.raw, revision.raw) else {
            throw NSError(domain: stringBytes { exact_snapshot_error(snapshot.raw, $0) }, code: 1)
          }
          #if CANVAS_FIELD_EVENTS
            snapshot.publishNativeInputs(session)
          #endif
        } else {
          try apply(revision)
        }
        canvasFrame.present(self, revision: revision.header.revision)
        failure?.removeFromSuperview()
        failure = nil
        notifyCanvasPublished()
      #else
        try apply(revision)
        #if CAPTURED_SHOWN && !ALERTS && !HREFS && !FIELD_KEYS && !HOVER
          if let raw = exact_session_shown_identity(session) {
            snapshot?.authority = ShownAuthority(raw)
          }
        #endif
      #endif
      #if FIELD
        settleFields(queuedEdits)
      #endif
      drainWorldPosts()
    } catch {
      notifyCanvasRefused(error)
      var ack = ExactSceneAcknowledgement(
        session: revision.header.session,
        revision: revision.header.revision,
        generation: revision.header.generation
      )
      #if CANVAS
        if revision.header.whole != 0 {
          var message = String(describing: error)
          if !seeded("drops-refusal"), !settleCanvasPublication(session, &ack, refused: true) {
            message += "; " + sessionError()
          }
          #if DEVELOPMENT
            refusedChanges += 1
          #endif
          #if RESIDENT
            opening?.finish(.refused(message))
          #endif
          refuse(message)
          return
        }
      #endif
      #if RESIDENT
        if let opening {
          refusedChanges += 1
          let message = String(describing: error)
          #if CANVAS
            let retry =
              seed != "drops-refusal" && settleCanvasPublication(session, &ack, refused: true)
          #else
            let retry =
              seed != "drops-refusal" && revision.header.whole == 0
              && exact_session_refuse(session, &ack)
          #endif
          if retry {
            if argument("--host-seed") == "misattributes-open-frame-retry" {
              opening.finish(.refused(message))
            }
            nextOpenFrame = opening
            take()
          } else {
            opening.finish(.refused(message))
            refuse(message)
          }
          return
        }
      #endif
      refuse(String(describing: error))
      #if DEVELOPMENT
        refusedChanges += 1
        if seed == "drops-refusal" { return }
      #endif
      #if CANVAS
        if settleCanvasPublication(session, &ack, refused: true) { take() }
      #else
        if revision.header.whole == 0 && exact_session_refuse(session, &ack) { take() }
      #endif
      return
    }
    observeLaunchCommit(self, revision.header.revision)
    syncTestIdentifiers(session)
    captureViewportFrame(revision.header.revision)
    #if DIALOG_COMMANDS && DEVELOPMENT
      let holdDialogAck =
        (seeded("holds-dialog-ack") || seeded("dispatches-before-dialog-ack"))
          && revision.header.whole == 0
        ? CACurrentMediaTime() + 0.4 : 0
      if holdDialogAck != 0 { DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {} }
    #endif
    // The acknowledgement is after this turn's layout and before another input turn.
    // It also waits for UIKit's bar chrome, which can still move after a pop's didShow.
    acknowledgement = CFRunLoopObserverCreateWithHandler(
      nil,
      CFRunLoopActivity.beforeWaiting.rawValue,
      true,
      CFIndex.max - 1
    ) { [weak self] observer, _ in
      guard let self = self, let session = self.session, let snapshot = self.snapshot else {
        CFRunLoopObserverInvalidate(observer)
        return
      }
      self.layoutIfNeeded()
      #if DIALOG_COMMANDS && DEVELOPMENT
        if holdDialogAck != 0 && CACurrentMediaTime() < holdDialogAck { return }
      #endif
      self.notifyLateScrollFrame()
      #if NAVIGATION
        if self.barsMoving() && !self.seeded("answers-moving-bar") { return }
      #endif
      #if ALERTS
        if self.dialogues.moving { return }
      #endif
      CFRunLoopObserverInvalidate(observer)
      let h = snapshot.header
      var ack = ExactSceneAcknowledgement(
        session: h.session,
        revision: h.revision,
        generation: h.generation
      )
      #if DEVELOPMENT
        if self.seed == "never-acknowledges" {
          #if RESIDENT
            opening?.finish(.refused("acknowledge the open frame after presentation"))
          #endif
          self.acknowledgement = nil
          #if DIALOG_COMMANDS
            self.heldDialogPresses.removeAll()
          #endif
          if self.presentationIsSettled { self.afterPresentation?() }
          return
        }
      #endif
      #if CANVAS
        let accepted = settleCanvasPublication(session, &ack, refused: false)
      #elseif DIALOG_COMMANDS
        #if RESIDENT
          let unselectedStart =
            self.dialogWitness != nil && !self.usesDialogCommands ? CACurrentMediaTime() : 0
          let accepted =
            self.usesDialogCommands
            ? earlyDialogAck || self.dialogues.acknowledge(session, &ack)
            : exact_session_acknowledge(session, &ack)
          if accepted, !self.usesDialogCommands {
            if self.usesNativeDialogInvokers { self.dialogues.publishRetiredStack() }
            if let witness = self.dialogWitness {
              self.dialogues.readCommandWork(
                witness,
                ack.revision,
                calls: 0,
                micros: (CACurrentMediaTime() - unselectedStart) * 1_000_000
              )
            }
          }
        #elseif DEVELOPMENT
          let accepted = earlyDialogAck || self.dialogues.acknowledge(session, &ack)
        #else
          let accepted = self.dialogues.acknowledge(session, &ack)
        #endif
      #else
        let accepted = exact_session_acknowledge(session, &ack)
      #endif
      #if RESIDENT
        if accepted {
          opening?.finish(.presented)
        } else {
          let error = self.sessionError()
          opening?.finish(.refused(error))
          self.refuse(error)
        }
      #else
        if !accepted { self.refuse(self.sessionError()) }
      #endif
      self.acknowledgement = nil
      self.fieldCompletionAcknowledged(accepted)
      #if DIALOG_COMMANDS
        let held = self.heldDialogPresses
        self.heldDialogPresses = []
        if accepted {
          for release in held { release() }
        }
      #endif
      if accepted { self.notifyCanvasImageMountAcknowledged() }
      DispatchQueue.main.async { [weak self] in
        #if CANVAS && IMAGES
          if accepted { self?.flushCanvasImageSizes() }
        #endif
        self?.take()
        #if DEVELOPMENT
          if self?.presentationIsSettled == true { self?.afterPresentation?() }
        #endif
      }
    }
    CFRunLoopAddObserver(CFRunLoopGetMain(), acknowledgement, .commonModes)
  }

  @objc func press(_ control: UIControl) {
    guard let snapshot = snapshot,
      seeded("accepts-removed-control") || views[UInt32(clamping: control.tag)] === control,
      let n = snapshot.node(UInt32(control.tag)),
      !snapshot.inert(n.node),
      n.flags & SceneFlag.disabled == 0
    else { return }
    #if DIALOG_COMMANDS
      #if RESIDENT
        let waitsForDialogCommands = usesDialogCommands
      #else
        let waitsForDialogCommands = true
      #endif
      if waitsForDialogCommands && acknowledgement != nil
        && !seeded("dispatches-before-dialog-ack")
      {
        guard heldDialogPresses.count < 64 else {
          refuse("finish presenting the dialog before pressing again")
          return
        }
        let target = pressTarget(n.node, n.generation, in: snapshot)
        guard let shown = snapshot.shown(target) else { return }
        heldDialogPresses.append { [weak self, weak control] in
          guard let self, let control, control.window != nil else { return }
          if let front = self.dialogues.owner(), front !== self.dialogues.hostController() {
            guard let view = front.viewIfLoaded, control.isDescendant(of: view) else { return }
          }
          let captured = shown.target
          let node = self.snapshot.flatMap { snapshot -> UInt32? in
            guard let node = snapshot.node(captured.node), node.generation == captured.generation,
              !snapshot.inert(node.node), node.flags & SceneFlag.disabled == 0
            else { return nil }
            return node.node
          }
          self.dispatchPress(node, captured: captured, shown: shown)
        }
        return
      }
    #endif
    dispatchPress(n.node, generation: n.generation, snapshot: snapshot)
  }

  @inline(__always)
  private func pressTarget(
    _ node: UInt32, _ generation: UInt32, in snapshot: Snapshot
  ) -> ExactSceneTarget {
    var target = ExactSceneTarget(
      revision: snapshot.header.revision, node: node, generation: generation
    )
    if seeded("press-without-generation") { target.generation = 0 }
    return target
  }

  @inline(__always)
  private func dispatchPress(
    _ node: UInt32?, generation: UInt32 = 0, snapshot: Snapshot? = nil,
    captured: ExactSceneTarget? = nil, shown: CapturedPress? = nil
  ) {
    if let node {
      if followHref(node) { return }
      #if ALERTS
        if dialogues.activate(node) { return }
      #endif
    }
    let target: ExactSceneTarget
    if let captured {
      target = captured
    } else {
      guard let node, let snapshot else { return }
      target = pressTarget(node, generation, in: snapshot)
    }
    #if DEVELOPMENT
      pressSink?(target)
      #if RESIDENT
        hostWitness.delivered()
      #endif
    #endif
    #if CAPTURED_SHOWN || CANVAS_FIELD_EVENTS
      if let input = shown ?? snapshot?.shown(target) { deliverPress(input) }
    #elseif !CAPTURED_SESSION
      guard let session = session else { return }
      var press = target
      if !exact_session_press(session, &press) { refuse(sessionError()) }
      runPosted()
    #endif
  }

  #if CAPTURED_SHOWN || CANVAS_FIELD_EVENTS
    private typealias CapturedPress = ShownTarget

    func deliverPress(_ shown: ShownTarget) {
      guard let session else { return }
      var target = shown.target
      var queued = false
      let accepted = exact_session_press(session, &target, shown.authority.raw, &queued)
      if !accepted {
        refuse(sessionError())
      }
      if queued { runPosted(shown: true) }
    }

    func runPosted(shown: Bool = false) {
      #if FIELD
        postedRuns += 1
      #endif
      let observeClose = listPostsClose()
      DispatchQueue.main.async { [weak self] in
        guard let self = self, let session = self.session else { return }
        var publish = true
        #if CANVAS_FIELD_EVENTS
          let accepted =
            shown ? exact_canvas_run_native(session, &publish) : exact_session_run(session)
        #else
          let accepted =
            shown ? exact_session_run_shown(session, &publish) : exact_session_run(session)
        #endif
        if !accepted { self.refuse(self.sessionError()) }
        #if FIELD && DEVELOPMENT
          self.worked("input-turn", 0)
        #endif
        self.fieldCompletionDidRun(session, reported: accepted && publish)
        if publish { self.take() }
        if accepted && publish && observeClose { self.recordListCloseWake() }
        #if FIELD
          self.postedRuns -= 1
          if !publish { self.settleFields() }
          self.fieldCompletionInputsDrained(self.postedRuns)
        #endif
        #if DEVELOPMENT
          if self.presentationIsSettled { self.afterPresentation?() }
        #endif
      }
    }
  #else
    private typealias CapturedPress = Never

    func runPosted() {
      #if FIELD
        postedRuns += 1
      #endif
      DispatchQueue.main.async { [weak self] in
        guard let self = self, let session = self.session else { return }
        if !exact_session_run(session) { self.refuse(self.sessionError()) }
        #if FIELD && DEVELOPMENT
          self.worked("input-turn", 0)
        #endif
        self.take()
        #if FIELD
          self.postedRuns -= 1
        #endif
        #if DEVELOPMENT
          if self.presentationIsSettled { self.afterPresentation?() }
        #endif
      }
    }
  #endif
}
