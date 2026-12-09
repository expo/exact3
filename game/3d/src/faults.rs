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

#[cfg(debug_assertions)]
#[cfg(all(debug_assertions, not(exact_baked_shaders)))]
pub(crate) fn apply_shader_faults(faults: u64, text: &mut String) {
    for (fault, from, to) in [
        (
            SolidsFault::GlowPhaseIgnored,
            "let p = f32(k.z) / 256.0;",
            "let p = 0.0;",
        ),
        (SolidsFault::GlowTickLow, "k.x, k.y, p", "k.x, 0u, p"),
        (
            SolidsFault::ColourAfterEncoding,
            "c += lit_direct(n, v, l[0].xyz, l[1].rgb * l[0].w, base, metallic, alpha) * sun;",
            "c += pow(lit_direct(n, v, l[0].xyz, vec3f(l[0].w), base, metallic, alpha), \
             vec3f(1.0 / 2.4)) * l[1].rgb * sun;",
        ),
        (
            SolidsFault::DiffuseWithoutPi,
            "let diffuse = (1.0 - metallic) * into * base / LIT_PI;",
            "let diffuse = (1.0 - metallic) * into * base;",
        ),
        (
            SolidsFault::DiffuseUnattenuated,
            "let diffuse = (1.0 - metallic) * into * base / LIT_PI;",
            "let diffuse = (1.0 - metallic) * base / LIT_PI;",
        ),
        (
            SolidsFault::DiffuseUnattenuated,
            "let diffuse = (1.0 - metallic) * (1.0 - ed) * base",
            "let diffuse = (1.0 - metallic) * base",
        ),
        (
            SolidsFault::GlossyUnfitted,
            "let ambient = diffuse + glossy * (f0 * ab.x + ab.y);",
            "let ambient = diffuse + glossy * f0;",
        ),
        (
            SolidsFault::FogPerspectiveOnly,
            "c = mix(c, l[5].rgb, 1.0 - exp(-optical));",
            "c = mix(c, l[5].rgb, select(0.0, 1.0 - exp(-optical), e.w > 0.0));",
        ),
        (
            SolidsFault::FogIgnoresHeight,
            "optical = l[5].w * exp(-l[6].w * (eye.y - l[7].x)) * far * spread;",
            "optical = l[5].w * far;",
        ),
        (
            SolidsFault::SkyLinear,
            "return mix(l[5].rgb, l[4].rgb, sqrt(d.y));",
            "return mix(l[5].rgb, l[4].rgb, d.y);",
        ),
        (
            SolidsFault::MetalAsDielectric,
            "let f0 = mix(vec3f(0.04), base, metallic);",
            "let f0 = vec3f(0.04);",
        ),
        (
            SolidsFault::NormalOverScale,
            "normal * vec3f(s.y * s.z, s.x * s.z, s.x * s.y) * outward",
            "normal / s",
        ),
        (
            SolidsFault::DeclinedReceives,
            "if (lit_payloads[in.material].v[2].z != 0.0) {",
            "if (false) {",
        ),
        (
            SolidsFault::MetalUnread,
            "if ((flags & 12u) != 0u) {",
            "if (false) {",
        ),
        (
            SolidsFault::FinestSkipped,
            "for (var i = 0u; i < LIT_CASCADES; i++) {",
            "for (var i = 1u; i < LIT_CASCADES; i++) {",
        ),
        (
            SolidsFault::ReceiverUnmoved,
            "let lean = 1.5 + sqrt(1.0 - cosine * cosine);",
            "let lean = 0.0;",
        ),
        (
            SolidsFault::FlipInterpolated,
            "let pose = lit_pose(record.pose);",
            "let pose = exact_pose(record.pose);",
        ),
        (
            SolidsFault::GrazingFloor,
            "let nv = max(dot(n, v), 1e-4);",
            "let nv = max(dot(n, v), 0.1);",
        ),
        (
            SolidsFault::PairClampedApart,
            "let e = clamp(dot(r, LIT_E * p), 0.0, 1.0);",
            "let e = dot(r, LIT_E * p);",
        ),
        (
            SolidsFault::PairClampedApart,
            "let b = clamp(k * k * k * k * k * dot(r, LIT_B * p), 0.0, e);",
            "let b = max(k * k * k * k * k * dot(r, LIT_B * p), 0.0);",
        ),
        (
            SolidsFault::PairClampedApart,
            "return vec2f(e - b, b);",
            "return vec2f(max(e - b, 0.0), b);",
        ),
        (
            SolidsFault::PairToOldEdge,
            "let e = clamp(dot(r, LIT_E * p), 0.0, 1.0);",
            "let e = dot(r, LIT_E * p);",
        ),
        (
            SolidsFault::PairToOldEdge,
            "let b = clamp(k * k * k * k * k * dot(r, LIT_B * p), 0.0, e);",
            "let b = max(k * k * k * k * k * dot(r, LIT_B * p), 0.0);",
        ),
        (
            SolidsFault::PairToOldEdge,
            "return vec2f(e - b, b);",
            "return vec2f(max(e - b, 0.0), b);",
        ),
        (
            SolidsFault::PairToOldEdge,
            "const LIT_E = mat4x4f(",
            "const LIT_E = mat4x4f(1.46717, -1.93106, 2.69265, -1.28295, -3.38518, 12.88923, \
             -17.44724, 5.78917, 5.48483, -20.65887, 23.68640, -5.97623, -2.53396, 9.03558, \
             -5.40193, -2.75730); const LIT_E_FITTED = mat4x4f(",
        ),
        (
            SolidsFault::PairToOldEdge,
            "const LIT_B = mat4x4f(",
            "const LIT_B = mat4x4f(1.31251, -4.31749, 5.13868, -2.09535, -1.58067, 9.95377, \
             -16.00008, 7.59229, 2.37555, -13.27417, 13.89978, -2.92677, -1.12609, 8.07251, \
             -1.85354, -1.19942); const LIT_B_FITTED = mat4x4f(",
        ),
        (
            SolidsFault::FlipWhole,
            "pose.scale = s1;",
            "pose.scale = s1; let p = &exact_pose_now; \
             pose.translation = vec3f((*p)[i * 10u], (*p)[i * 10u + 1u], (*p)[i * 10u + 2u]); \
             pose.rotation = normalize(vec4f((*p)[i * 10u + 3u], (*p)[i * 10u + 4u], \
             (*p)[i * 10u + 5u], (*p)[i * 10u + 6u]));",
        ),
    ] {
        if faults & (1 << fault as u64) != 0 {
            assert!(text.contains(from), "the seed {fault:?} finds its line");
            *text = text.replace(from, to);
        }
    }
}
