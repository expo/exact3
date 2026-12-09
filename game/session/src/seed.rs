/// A mutation a check must refuse, kept as a test (LLP 1177.010 W1). A release
/// build ignores it.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// Pending input polls while required assets have not arrived.
    ArrivingInputPolls,
    /// The session rests while input waits for a later tick.
    FutureInputRests,
    /// Waiting input requests a frame before it changes presentation.
    FutureInputDraws,
    /// A pointer in another view replaces or ends the held contact.
    ForeignContact,
    /// Sizes are pixels that must be whole, divided by the scale for points.
    OldSizeRule,
    /// A target's side is truncated, not rounded.
    Truncates,
    /// A target is as many pixels as its view has points.
    TargetInPoints,
    /// A resize keeps the old scale.
    ResizeIgnoresScale,
    /// The world is made without the game's identity.
    IdentityDropped,
    /// A load takes a save of any game.
    LoadAnyIdentity,
    /// A load starts the game over.
    LoadStartsOver,
    /// A frame's phase is read from the wall clock.
    WallPhase,
    /// A poisoned session's next call runs.
    ClearsPoison,
    /// The clock's readings may go back.
    ReadsGoBack,
    /// The cap is applied to the sum owed, and the fraction is dropped.
    CapsTheSum,
    /// Rest does not stop the clock: the time at rest is played after it.
    RestKeepsTime,
    /// The time owed is summed without saturating.
    SumOverflows,
    /// A game's identity is the default, zero, whatever the game states.
    DefaultIdentity,
    /// A resize to the size and scale a view has makes its target again.
    ResizeRemakes,
    /// The browser's shell runs a game's inspection outside the session's guard.
    Unguarded,
    /// The browser's shell drops the part of a millisecond of the time it is given.
    TimeTruncated,
    /// A load replaces the world before the readers' queue learns which it replaces.
    LateBind,
    /// A device event is stamped with the tick after the next.
    StampLate,
    /// A loss of focus releases nothing.
    FocusKeepsHeld,
    /// An action held by a host's control is pressed and released by its bound
    /// keys as if the control held nothing.
    ActionOwnedTwice,
    /// What is held leaves out the actions a host's controls hold.
    ActionsUnheld,
    /// A resume keeps the actions the host's controls held before it.
    ResumeKeepsActions,
    /// A pointer's half sixty-fourth rounds away from zero.
    PointerRoundsAway,
    /// A pointer's ray is cast through the view's rows counted from the bottom.
    RayUpsideDown,
    /// A contact is kept where it was pressed, not where it was last read.
    ContactKeepsPress,
    /// A gamepad's buttons and axes go to the keyboard's connection.
    PadOnKeys,
    /// A gamepad that leaves releases nothing.
    LeaveForgets,
    /// A rebinding admits none of the releases it causes.
    RebindDropsReleases,
    /// Resumed controls are admitted as presses again.
    ResumeAdmits,
    /// A load keeps the device rules of the world it replaced.
    LoadKeepsDevices,
    /// A device rebuilt forgets what is held.
    RebuildForgetsHeld,
    /// The hub visits every binding for each event.
    HubScansAll,
    /// What the hub makes of an event is a list of its own.
    RawAllocates,
    /// A held contact is resumed as it was last read, not as a contact begun.
    ContactResumedAsRead,
    /// A pad's buttons are not held.
    PadButtonsNotHeld,
    /// A pad's axes are not held.
    PadAxesNotHeld,
    /// What a pad held is held after it leaves.
    LeftPadHeld,
    /// Resumed pads join player zero.
    PadsResumedOnePlayer,
    /// A rebinding keeps a pad's axes held that the hub lets go of.
    RebindKeepsAxes,
    /// Resume data is told the hub unchecked.
    ResumeDataUnchecked,
    /// Resume data made under other bindings is resumed as if made under these.
    ResumeIgnoresBindings,
    /// A restored world is not reconciled with the hub.
    RestoreCallsNobody,
    /// A reconciliation presses what the hub holds and the world does not.
    ReconcilePresses,
    /// A reconciliation leaves the world's axes as they are.
    ReconcileSkipsAxes,
    /// A reconciliation leaves the world's contacts as they are.
    ReconcileSkipsContacts,
    /// Device rules are installed as if the world were reconciled with them.
    InstalledSettled,
    /// A live start leaves the controls held by its save stuck.
    LiveResumeDoesNothing,
    /// A live resume chooses releases at the first tick instead of when marked.
    LiveResumeAtTick,
    /// The rules keep one pointer read for every view.
    OnePointer,
    /// A record arrives whatever its bytes hash to.
    DigestUnchecked,
    /// The world presents and a frame is drawn before `start` has arrived.
    ShowsArriving,
    /// A rebuilt device's layers are not written again from what the producers kept.
    LayersNotReplayed,
    /// The world presents once the rows of `start` are in the producers, and its
    /// frames write them to the device: no upload writes any.
    OpensAtCopy,
    /// A record's data is checked again at each step of its arrival.
    ChecksEachStep,
    /// A rebuilt device's layers are written again with the world presenting.
    RebuildLeavesGateOpen,
    /// A tape is told of an advance's ticks once, after all of them.
    TapeOncePerAdvance,
    /// A contact's moves are held only while a tape records.
    CoalesceOnlyTaped,
    /// A contact's down, up or cancel commits every contact's held move.
    FlushEveryContact,
    /// A contact holds its latest move alone, losing how far it strayed.
    HoldLatestOnly,
    /// A paused world is given the held moves though no tick runs.
    CommitWhilePaused,
    /// A replacement tape is made while the old one still records.
    TapeBeforeDetach,
    /// Taking the tape away drops the held moves.
    UntapeDropsHeld,
    /// A world a capsule supplies is reconciled with the devices.
    SupplyReconciles,
    /// A tape detached from a healthy session drops what its log holds past what it saw.
    DetachDropsLog,
    /// A save holds no held move.
    SaveDropsHeld,
    /// A save queues the held moves, so a later move cannot replace them.
    SaveFlushesHeld,
    /// A supply is given the move held when it was installed.
    SupplyKeepsHeld,
    /// A held move its tape refuses is dropped.
    RefusedMoveDropped,
    /// A taped advance presents each tick.
    PresentEachTick,
    /// A lit view's statement of an attached view, made while a shelf's or an
    /// arrival's producers hold the renderer, is not refused.
    LateLitUnchecked,
    /// A step of a game's own arrival runs a tick of the world.
    ArrivingTicks,
    /// A game's arrival is given to a host's callback outside the session's guard.
    ArrivesUnguarded,
    /// A game's arrival is given the default bound a step, not the host's.
    BoundIgnored,
    /// A game's shelf begins at the default bound, not the bound the host set
    /// before it shelved.
    ShelfBoundDefault,
    /// A timed advance leaves the views settled.
    TimedViewsSettled,
    /// A timed advance leaves the clock settled.
    TimedClockSettled,
    /// A rebuild takes the new generation and drops the pending commands before
    /// the renderer accepts the generation.
    RebuildCommitsFirst,
}
