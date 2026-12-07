/// A behaviour broken on purpose, for a check to refuse.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolidsFault {
    /// Every material's payload is written again at each sync, and the producer
    /// asks for every moved pose so that it syncs.
    RewriteEachSync,
    /// The sun's light is encoded before its colour multiplies it.
    ColourAfterEncoding,
    /// Diffuse light is not divided by pi.
    DiffuseWithoutPi,
    /// A metal reflects as a dielectric does.
    MetalAsDielectric,
    /// An override is written into its material's shared payload.
    OverrideShared,
    /// Back faces are culled whatever the material says.
    CullAlways,
    /// Fog is as thick at every height.
    FogIgnoresHeight,
    /// The sky turns from the horizon in proportion to height.
    SkyLinear,
    /// A changed light leaves the lights' payload as it was.
    LightsUnwritten,
    /// Diffuse light is not weighted by what the surface does not reflect.
    DiffuseUnattenuated,
    /// The sky's glossy light is weighted by F0 alone, with no split-sum fit.
    GlossyUnfitted,
    /// A mirrored owner's solid is drawn as an unmirrored one is.
    HandednessIgnored,
    /// Fog is applied only under a perspective lens.
    FogPerspectiveOnly,
    /// Word 0 of each solid's record is written with a value no shader may read.
    WordZeroScribbled,
    /// Whether a solid's payload is its own is found by reading every material.
    OwnershipScanned,
    /// A material's shared payload is allocated at its first use without an
    /// override.
    SharedAtPlainUse,
    /// A light's values are checked after its record and state change, and the
    /// lights' payload is allocated before any is checked.
    LightsCheckedLate,
    /// A normal is divided by its pose's scale.
    NormalOverScale,
    /// A solid whose scale changes handedness is drawn between ticks at the
    /// mixed pose.
    FlipInterpolated,
    /// The direct term takes a view's cosine as 0.1 where it is less.
    GrazingFloor,
    /// The glossy pair's terms are each held at zero alone, not the whole to
    /// one and the added term to the whole.
    PairClampedApart,
    /// The glossy pair is the one fitted to n·v 0.02 alone, its terms each
    /// held at zero.
    PairToOldEdge,
    /// A solid whose scale changes handedness is drawn and reported between
    /// ticks at the later tick's whole pose.
    FlipWhole,
    /// A cascade is fitted where the camera is, not at whole texels.
    CascadeUnsnapped,
    /// A cascade reaches no farther toward the sun than its sphere.
    CascadeAtTheView,
    /// A cascade's box is its sphere's, a half percent wider, at every size.
    CascadeFixedPadding,
    /// A point is read from the cascades after the finest: what a seam steps
    /// to.
    FinestSkipped,
    /// A cut-out is drawn whole into depth.
    CutOutWholeInDepth,
    /// A blended solid is drawn into the cascades.
    PaneCasts,
    /// The cascades are fitted again at every frame.
    RefitEachFrame,
    /// A forgotten view's fit is kept.
    FitsKept,
    /// A cascade's casters are drawn with no depth bias.
    CastersUnbiased,
    /// The cascades are read through a comparison that does not filter.
    ShadowUnfiltered,
    /// A receiver is compared where it is, not moved out along its normal.
    ReceiverUnmoved,
    /// A material that declines to cast is drawn into the cascades.
    DeclinedCasts,
    /// A material that declines the sun's shadow receives it.
    DeclinedReceives,
    /// A move that turns an owner's handedness leaves its model counted in the
    /// winding it was drawn in.
    TurnsUncounted,
    /// A model's stand-ins are drawn after it has arrived.
    StandInKept,
    /// The placeholder is drawn under a stand-in.
    PlaceholderUnderStandIn,
    /// The parts of an owner whose stand-in was written are not drawn once
    /// its model has arrived.
    StoodUndrawn,
    /// A stand-in drawn is not in the look report.
    StandInUnreported,
    /// A model not arrived draws no placeholder for an owner with no stand-in.
    StoodWithoutStandIn,
    /// An override's metallic and roughness are not read.
    MetalUnread,
    /// A model's stand-in is the record of its owner's spot.
    StandInOnSpot,
    /// A model's parts are given a batch of each class and winding, whoever
    /// draws in them.
    EmptyBatches,
    /// A glow is drawn at the start of its displayed tick whatever the phase.
    GlowPhaseIgnored,
    /// A glow's displayed tick is read as its low word alone: a 32-bit tick.
    GlowTickLow,
    /// Pipelines are created eagerly on the first frame instead of lazily on first draw.
    EagerPipelines,
}
