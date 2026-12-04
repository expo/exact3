use crate::{PhysicsConfig, SoftCoeffs};
use exact_game_core::Data;

/// The named frequency must be positive and at most `max_hz()` in this world.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyRange {
    pub field: &'static str,
    // Debugging a refused step must not link float formatting into a game.
    max_hz_bits: u32,
}

impl FrequencyRange {
    pub fn max_hz(self) -> f32 {
        f32::from_bits(self.max_hz_bits)
    }
}

/// Inclusive limits of the swept-placement and signed-depth certificates.
pub const SWEEP_MAX_RATE: f32 = 8_388_608.;
pub const SWEEP_MAX_COORDINATE: f32 = 2_097_152.;
pub const SWEEP_MAX_SUPPORT_COORDINATE: f32 = 134_217_728.;
pub const SWEEP_MIN_RADIUS: f32 = 1. / 1_048_576.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SweepBound {
    Rate,
    Coordinate,
    SupportCoordinate,
    SolidRadius,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepError {
    Invalid(&'static str),
    FrequencyRange(FrequencyRange),
    SweepDomain {
        body: crate::EntityKey,
        bound: SweepBound,
        value_bits: u64,
    },
    IncompatiblePrescribedPaths(crate::Pair),
    /// The contacting roots and the prescribed root driving each, in contact order.
    PrescribedSqueeze {
        contact: crate::Pair,
        sources: [crate::EntityKey; 2],
    },
    Overflow(&'static str),
    Capacity {
        field: &'static str,
        required: u64,
        limit: u64,
    },
    SubnormalEnvironment,
}

/// The magnitudes a body may bring into a step (LLP 1188 D2): a dynamic
/// body's inverse mass, each term of its inverse inertia, its reach, which
/// bounds every lever arm, and each component of its linear and angular
/// velocity. Inside them, with a combined friction coefficient of at most
/// 2^28, no product in a solver kernel overflows binary32.
pub const MAX_INVERSE_MASS: f32 = 1048576.0;
pub const MIN_INVERSE_MASS: f32 = 1.0 / 1048576.0;
pub const MAX_INVERSE_INERTIA: f32 = 1048576.0;
pub const MAX_LEVER_ARM: f32 = 65536.0;
pub const MAX_SPEED: f32 = 16384.0;

/// Check one portable logical capacity before publishing the tick.
pub fn capacity(
    field: &'static str,
    required: u64,
    limit: impl Into<u64>,
) -> Result<(), StepError> {
    let limit = limit.into();
    if required > limit {
        Err(StepError::Capacity {
            field,
            required,
            limit,
        })
    } else {
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Data)]
#[data(name = "exact.physics.limits")]
pub struct Limits {
    pub max_bodies: u32,
    pub max_colliders: u32,
    pub max_active_pairs: u32,
    pub max_manifolds: u32,
    pub max_touching_pairs: u32,
    pub max_joints: u32,
    pub max_substeps: u32,
    pub max_iterations: u32,
    pub max_relaxation_iterations: u32,
    pub max_constraint_rows: u32,
    pub max_ccd_advances: u32,
    pub max_impacts: u32,
    pub max_scratch_bytes: u32,
    pub max_entity_slots: u32,
    pub max_map_row_slots: u32,
    pub rebuild_keys_per_tick: u32,
}

impl Default for Limits {
    /// The empty scene profile: it admits no body. A game supplies the
    /// capacities for its content, most simply with [`Limits::sized`].
    fn default() -> Self {
        Self {
            max_bodies: 0,
            max_colliders: 0,
            max_active_pairs: 0,
            max_manifolds: 0,
            max_touching_pairs: 0,
            max_joints: 0,
            max_substeps: 4,
            max_iterations: 1,
            max_relaxation_iterations: u32::MAX,
            max_constraint_rows: 0,
            max_ccd_advances: 16,
            max_impacts: 0,
            max_scratch_bytes: 0,
            max_entity_slots: 0,
            max_map_row_slots: 0,
            rebuild_keys_per_tick: 1,
        }
    }
}

impl Limits {
    /// Limits for a world of at most `bodies` collider parts on rigid roots (a
    /// root with several parts counts once for each), each a candidate of at
    /// most `contacts` others, of which at most `swept` sweep. A candidate is
    /// a part whose bounds for the tick (its shape, the slop and its motion)
    /// meet this part's, touching or not: two balls whose boxes overlap are
    /// candidates though they do not touch. A world with more candidates than
    /// `contacts` states is refused by `max_active_pairs`. With
    /// `pairs = bodies * contacts`, each product saturating at `u32::MAX`:
    ///
    /// | Field | Value | Why |
    /// |---|---|---|
    /// | `max_bodies`, `max_colliders`, `max_joints` | `bodies` | a root per part at most, a joint per body |
    /// | `max_touching_pairs`, `max_manifolds`, `max_map_row_slots` | `pairs` | each contact counted from both of its bodies, which leaves room for a second manifold of a compound pair |
    /// | `max_active_pairs` | `2 * pairs` | each candidate pair counted from both of its parts, with as many again for a compound pair's parts |
    /// | `max_constraint_rows` | `12 * pairs + bodies` | four points of a normal and two tangent rows (two points of two rows in 2D), and a row a joint |
    /// | `max_impacts` | `swept * contacts` | each swept body striking each of its contacts once a tick; more are reported, not refused |
    /// | `max_scratch_bytes` | `128 * active + 256 * bodies + 64 * (2 * swept * contacts + 1) + 192 * rows` | the strides the step charges for candidates, bodies, sweeps and rows |
    /// | `max_substeps`, `max_iterations`, `max_relaxation_iterations` | `16` | the configuration's caps, above the default 4, 1 and 1 |
    /// | `max_ccd_advances` | `16` | advances a swept trajectory takes in a substep before it is clamped |
    /// | `max_entity_slots` | `2^20` | every entity of the world, physics or not, is addressed by its index |
    /// | `rebuild_keys_per_tick` | `64` | keys a migrated world's rebuild examines a tick |
    pub fn sized(bodies: u32, contacts: u32, swept: u32) -> Self {
        let mul = |a: u32, b: u32| a.saturating_mul(b);
        let pairs = mul(bodies, contacts);
        let active = mul(2, pairs);
        let rows = mul(12, pairs).saturating_add(bodies);
        let sweeps = mul(2, mul(swept, contacts)).saturating_add(1);
        let scratch = [(active, 128), (bodies, 256), (sweeps, 64), (rows, 192)]
            .into_iter()
            .fold(0u32, |sum, (count, stride)| {
                sum.saturating_add(mul(count, stride))
            });
        Self {
            max_bodies: bodies,
            max_colliders: bodies,
            max_active_pairs: active,
            max_manifolds: pairs,
            max_touching_pairs: pairs,
            max_joints: bodies,
            max_substeps: 16,
            max_iterations: 16,
            max_relaxation_iterations: 16,
            max_constraint_rows: rows,
            max_ccd_advances: 16,
            max_impacts: mul(swept, contacts),
            max_scratch_bytes: scratch,
            max_entity_slots: 1 << 20,
            max_map_row_slots: pairs,
            rebuild_keys_per_tick: 64,
        }
    }

    pub fn validate(&self) -> Result<(), StepError> {
        if self.max_substeps == 0 || self.max_iterations == 0 {
            return Err(StepError::Invalid("solver iteration limits"));
        }
        if self.rebuild_keys_per_tick == 0 {
            return Err(StepError::Invalid("rebuild_keys_per_tick"));
        }
        Ok(())
    }

    /// Charge a run of scratch entries against the bytes already staged.
    pub fn scratch_bytes(&self, used: u64, count: u64, stride: u64) -> Result<u64, StepError> {
        let total = count
            .checked_mul(stride)
            .and_then(|n| used.checked_add(n))
            .ok_or(StepError::Overflow("scratch bytes"))?;
        capacity(
            "max_scratch_bytes",
            total,
            u64::from(self.max_scratch_bytes),
        )?;
        Ok(total)
    }
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            dt: 1.0 / 60.0,
            contact_hertz: 30.0,
            contact_damping_ratio: 1.0,
            slop: 0.005,
            max_push_out_speed: 3.0,
            restitution_threshold: 1.0,
            linear_sleep_speed: 0.05,
            angular_sleep_speed: 0.05,
            substeps: 4,
            velocity_iterations: 1,
            relaxation_iterations: 1,
            quiet_ticks: 30,
        }
    }
}

impl PhysicsConfig {
    pub fn validate(&self, limits: &Limits) -> Result<(), StepError> {
        limits.validate()?;
        if !self.dt.is_finite() || self.dt <= 0.0 {
            return Err(StepError::Invalid("dt"));
        }
        if self.substeps == 0 {
            return Err(StepError::Invalid("substeps"));
        }
        capacity("max_substeps", self.substeps.into(), limits.max_substeps)?;
        let h = self.dt / self.substeps as f32;
        if h == 0.0 {
            return Err(StepError::Invalid("dt / substeps"));
        }
        let max_hz = (0.25 / h).min(f32::MAX);
        if !self.contact_hertz.is_finite()
            || self.contact_hertz <= 0.0
            || self.contact_hertz > max_hz
        {
            return Err(StepError::FrequencyRange(FrequencyRange {
                field: "contact_hertz",
                max_hz_bits: max_hz.to_bits(),
            }));
        }
        for (name, value) in [
            ("contact_damping_ratio", self.contact_damping_ratio),
            ("slop", self.slop),
            ("max_push_out_speed", self.max_push_out_speed),
            ("restitution_threshold", self.restitution_threshold),
            ("linear_sleep_speed", self.linear_sleep_speed),
            ("angular_sleep_speed", self.angular_sleep_speed),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(StepError::Invalid(name));
            }
        }
        let soft = SoftCoeffs::compute(h, self.contact_hertz, self.contact_damping_ratio);
        if !soft.mass_scale.is_finite()
            || !soft.impulse_scale.is_finite()
            || !soft.bias_rate.is_finite()
        {
            return Err(StepError::Invalid("contact coefficients"));
        }
        if self.velocity_iterations == 0 {
            return Err(StepError::Invalid("velocity_iterations"));
        }
        let iterations = self.velocity_iterations.max(self.relaxation_iterations);
        capacity("max_iterations", iterations.into(), limits.max_iterations)?;
        capacity(
            "max_relaxation_iterations",
            self.relaxation_iterations.into(),
            limits.max_relaxation_iterations,
        )?;
        if !(1..=u32::from(u16::MAX)).contains(&self.quiet_ticks) {
            return Err(StepError::Invalid("quiet_ticks"));
        }
        Ok(())
    }
}

/// Which physics tier a rollback profile sizes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RollbackTier {
    Planar,
    Spatial,
}

/// How per-tick retained growth across a rollback window is bounded (LLP 1188 D1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RollbackDeltaBound {
    /// Conservative bound: every snapshot retains up to the full reachable image `L`.
    FullImage,
    /// Tighter bound proven from worst-case per-tick churn over the same portable table.
    Proven {
        changed_bodies_per_tick: u32,
        changed_colliders_per_tick: u32,
        changed_joints_per_tick: u32,
        changed_manifolds_per_tick: u32,
        changed_touching_per_tick: u32,
        touches_all_entities: bool,
        reconciles_cold_baseline: bool,
    },
    /// Unestablished bound (e.g. benchmark averages); always rejected at admission.
    Unproven(u64),
}

/// Portable installation envelope for CoW-paged rollback storage (LLP 1188 D1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RollbackProfile {
    pub tier: RollbackTier,
    pub limits: Limits,
    /// Checkpoint window `W` (`W + 1` snapshots reachable at once).
    pub checkpoint_window: u32,
    pub physics_retained_byte_budget: u64,
    /// Session maximum addressable entity slots, including empty pages.
    pub session_entity_slots: u32,
    /// High-water map row slots, including retained holes.
    pub session_map_row_slots: u32,
    /// Page row class for component columns (`64` or `512`).
    pub page_rows: u32,
    /// Whether `RollingResistance` is registered on the world.
    pub rolling_resistance: bool,
    /// Charge the shared `Transform` column once for physics-owned rows.
    pub charge_transform: bool,
    pub delta_bound: RollbackDeltaBound,
}

/// Admitted portable upper bounds for one rollback profile in bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RollbackReservation {
    /// Portable upper bound `L` for one reachable physics image.
    pub image_bytes: u64,
    /// Worst-case per-tick retained delta `D` (`image_bytes` for `FullImage`).
    pub delta_bytes: u64,
    /// Total reserved budget `(W + 1) * L` or `L + W * D`.
    pub total_bytes: u64,
}

const ALLOC_HEADER_BYTES: u64 = 32;
const PAGE_HEAD_BYTES: u64 = 64;
const TABLE_SLOT_BYTES: u64 = 16;
const SIDE_STRUCT_BYTES: u64 = 256;
const BTREE_FANOUT: u64 = 32;
const BTREE_MIN_FILL: u64 = 16;
const RADIX_FANOUT: u64 = 32;
const NODE_HEADER_BYTES: u64 = 96;
const CONTACT_STRIDE_BYTES: u64 = 24;
const IMPACT_STRIDE_BYTES: u64 = 48;
const FIXED_RESOURCE_BYTES: u64 = 1024;

fn checked_mul(a: u64, b: u64, what: &'static str) -> Result<u64, StepError> {
    a.checked_mul(b).ok_or(StepError::Overflow(what))
}

fn checked_add(a: u64, b: u64, what: &'static str) -> Result<u64, StepError> {
    a.checked_add(b).ok_or(StepError::Overflow(what))
}

fn checked_add_all(items: &[u64], what: &'static str) -> Result<u64, StepError> {
    let mut sum = 0u64;
    for &item in items {
        sum = checked_add(sum, item, what)?;
    }
    Ok(sum)
}

fn component_page_payload_bytes(
    row_bytes: u64,
    align: u64,
    page_rows: u64,
) -> Result<u64, StepError> {
    let min_align = align.max(8);
    let rem = PAGE_HEAD_BYTES % min_align;
    let offset = if rem == 0 {
        PAGE_HEAD_BYTES
    } else {
        checked_add(PAGE_HEAD_BYTES, min_align - rem, "page offset")?
    };
    let rows = checked_mul(page_rows, row_bytes, "page payload")?;
    checked_add(offset, rows, "page payload")
}

fn column_image_bytes(
    row_bytes: u64,
    align: u64,
    max_live_rows: u64,
    addressable_pages: u64,
    page_rows: u64,
) -> Result<u64, StepError> {
    let occupied_pages = max_live_rows.min(addressable_pages);
    let payload = component_page_payload_bytes(row_bytes, align, page_rows)?;
    let side_marks = checked_mul(page_rows, 8, "side marks")?;
    let per_page = checked_add_all(
        &[payload, side_marks, ALLOC_HEADER_BYTES * 2],
        "column page",
    )?;
    let pages_bytes = checked_mul(occupied_pages, per_page, "column pages")?;
    // Charge Table.slots and Column.sides for the entire addressable range including empty pages.
    let slot_side = checked_add(TABLE_SLOT_BYTES, SIDE_STRUCT_BYTES, "column metadata")?;
    let range_bytes = checked_mul(addressable_pages, slot_side, "column metadata")?;
    checked_add_all(
        &[pages_bytes, range_bytes, ALLOC_HEADER_BYTES * 2],
        "column total",
    )
}

fn btree_nodes_and_height(keys: u64) -> Result<(u64, u64), StepError> {
    if keys == 0 {
        return Ok((1, 1));
    }
    let mut nodes = 0u64;
    let mut height = 0u64;
    let mut level = keys.div_ceil(BTREE_MIN_FILL);
    loop {
        nodes = checked_add(nodes, level, "btree nodes")?;
        height += 1;
        if level <= 1 {
            return Ok((nodes, height));
        }
        level = level.div_ceil(BTREE_MIN_FILL);
    }
}

fn paged_map_image_bytes(
    key_bytes: u64,
    entry_stride_bytes: u64,
    max_keys: u64,
    slot_hwm: u64,
) -> Result<u64, StepError> {
    let (index_nodes, _) = btree_nodes_and_height(max_keys)?;
    let node_payload = checked_mul(
        BTREE_FANOUT,
        checked_add(key_bytes, 8, "btree slot")?,
        "btree node",
    )?;
    let node_alloc = checked_add_all(
        &[ALLOC_HEADER_BYTES, NODE_HEADER_BYTES, node_payload],
        "btree node",
    )?;
    let index_bytes = checked_mul(index_nodes, node_alloc, "btree index")?;
    if entry_stride_bytes == 0 {
        return Ok(index_bytes);
    }
    let page_class = if entry_stride_bytes > 128 { 64 } else { 512 };
    let leaf_pages = slot_hwm.max(1).div_ceil(page_class);
    let page_payload = component_page_payload_bytes(entry_stride_bytes, 8, page_class)?;
    let page_marks = checked_mul(page_class, 8, "map marks")?;
    let leaf_alloc = checked_add_all(
        &[
            page_payload,
            page_marks,
            ALLOC_HEADER_BYTES * 3,
            NODE_HEADER_BYTES,
        ],
        "map leaf",
    )?;
    let leaves_bytes = checked_mul(leaf_pages, leaf_alloc, "map leaves")?;
    // Radix directory over row pages (32 children per branch node).
    let mut branch_nodes = 0u64;
    let mut cur = leaf_pages;
    while cur > 1 {
        cur = cur.div_ceil(RADIX_FANOUT);
        branch_nodes = checked_add(branch_nodes, cur, "radix nodes")?;
    }
    let branch_alloc = checked_add_all(
        &[ALLOC_HEADER_BYTES * 2, NODE_HEADER_BYTES, RADIX_FANOUT * 8],
        "radix node",
    )?;
    let dir_bytes = checked_mul(branch_nodes, branch_alloc, "radix directory")?;
    checked_add_all(&[index_bytes, leaves_bytes, dir_bytes], "paged map")
}

fn map_delta_bytes(
    key_bytes: u64,
    entry_stride_bytes: u64,
    max_keys: u64,
    slot_hwm: u64,
    changed: u64,
) -> Result<u64, StepError> {
    if changed == 0 {
        return Ok(0);
    }
    let (index_nodes, index_height) = btree_nodes_and_height(max_keys)?;
    let copied_index = index_nodes.min(checked_mul(changed, index_height, "index delta")?);
    let node_payload = checked_mul(
        BTREE_FANOUT,
        checked_add(key_bytes, 8, "btree slot")?,
        "btree node",
    )?;
    let node_alloc = checked_add_all(
        &[ALLOC_HEADER_BYTES, NODE_HEADER_BYTES, node_payload],
        "btree node",
    )?;
    let index_bytes = checked_mul(copied_index, node_alloc, "index delta")?;
    if entry_stride_bytes == 0 {
        return Ok(index_bytes);
    }
    let page_class = if entry_stride_bytes > 128 { 64 } else { 512 };
    let leaf_pages = slot_hwm.max(1).div_ceil(page_class);
    let copied_leaves = leaf_pages.min(changed);
    let page_payload = component_page_payload_bytes(entry_stride_bytes, 8, page_class)?;
    let page_marks = checked_mul(page_class, 8, "map marks")?;
    let leaf_alloc = checked_add_all(
        &[
            page_payload,
            page_marks,
            ALLOC_HEADER_BYTES * 3,
            NODE_HEADER_BYTES,
        ],
        "map leaf",
    )?;
    let leaves_bytes = checked_mul(copied_leaves, leaf_alloc, "map leaves delta")?;
    let mut radix_levels = 0u64;
    let mut cur = leaf_pages;
    while cur > 1 {
        cur = cur.div_ceil(RADIX_FANOUT);
        radix_levels += 1;
    }
    let branch_alloc = checked_add_all(
        &[ALLOC_HEADER_BYTES * 2, NODE_HEADER_BYTES, RADIX_FANOUT * 8],
        "radix node",
    )?;
    let dir_bytes = checked_mul(
        checked_mul(copied_leaves, radix_levels.max(1), "radix delta")?,
        branch_alloc,
        "radix delta",
    )?;
    checked_add_all(&[index_bytes, leaves_bytes, dir_bytes], "paged map delta")
}

impl RollbackProfile {
    fn validate_shape(&self) -> Result<(), StepError> {
        self.limits.validate()?;
        if ![64u32, 512].contains(&self.page_rows) {
            return Err(StepError::Invalid("page_rows"));
        }
        if self.session_entity_slots > self.limits.max_entity_slots
            || u64::from(self.limits.max_bodies) > u64::from(self.session_entity_slots)
            || u64::from(self.limits.max_colliders) > u64::from(self.session_entity_slots)
            || u64::from(self.limits.max_joints) > u64::from(self.session_entity_slots)
        {
            return Err(StepError::Invalid("rollback entity slot envelope"));
        }
        if self.session_map_row_slots > self.limits.max_map_row_slots
            || self.limits.max_manifolds > self.session_map_row_slots
        {
            return Err(StepError::Invalid("rollback map slot envelope"));
        }
        Ok(())
    }

    fn tier_column_rows(
        &self,
        changed_b: u64,
        changed_c: u64,
        changed_j: u64,
    ) -> ([(u64, u64, u64); 11], usize) {
        let b = u64::from(self.limits.max_bodies);
        let c = u64::from(self.limits.max_colliders);
        let j = u64::from(self.limits.max_joints);
        let bc = b.max(c);
        let changed_bc = changed_b.max(changed_c);
        let (body, vel, forces, mass, joint, j_imp) = match self.tier {
            RollbackTier::Planar => (16, 16, 12, 16, 44, 4),
            RollbackTier::Spatial => (16, 28, 24, 40, 52, 4),
        };
        let mut list = [
            (40, c, changed_c),
            (8, bc, changed_bc),
            (8, c, changed_c),
            (44, b, changed_b),
            (body, b, changed_b),
            (vel, b, changed_b),
            (forces, b, changed_b),
            (mass, b, changed_b),
            (joint, j, changed_j),
            (j_imp, j, changed_j),
            (0, 0, 0),
        ];
        let mut count = 10;
        if self.rolling_resistance {
            list[count] = (4, c, changed_c);
            count += 1;
        }
        (list, count)
    }

    /// Portable upper bound `L` for one reachable physics image (LLP 1188 D1).
    pub fn image_bytes(&self) -> Result<u64, StepError> {
        self.validate_shape()?;
        let page_rows = u64::from(self.page_rows);
        let entity_slots = u64::from(self.session_entity_slots);
        let addr_pages = entity_slots.div_ceil(page_rows);
        let mut total = FIXED_RESOURCE_BYTES;
        if self.charge_transform {
            let t = column_image_bytes(40, 4, entity_slots, addr_pages, page_rows)?;
            total = checked_add(total, t, "transform image")?;
        }
        let (cols, count) = self.tier_column_rows(0, 0, 0);
        for &(row_bytes, max_live, _) in &cols[..count] {
            let bytes = column_image_bytes(row_bytes, 4, max_live, addr_pages, page_rows)?;
            total = checked_add(total, bytes, "column image")?;
        }
        let (meta_stride, imp_stride) = match self.tier {
            RollbackTier::Planar => (52u64, 40u64),
            RollbackTier::Spatial => (72u64, 72u64),
        };
        let manifolds = u64::from(self.limits.max_manifolds);
        let row_hwm = u64::from(self.session_map_row_slots);
        let touching = u64::from(self.limits.max_touching_pairs);
        let metas = paged_map_image_bytes(24, meta_stride, manifolds, row_hwm)?;
        let impulses = paged_map_image_bytes(24, imp_stride, manifolds, row_hwm)?;
        // Charge both TouchingSet and BaselineTouchingSet for cold reconciliation.
        let touch_map = paged_map_image_bytes(16, 0, touching, 0)?;
        let baseline_map = touch_map;
        let contact_events = checked_add(
            ALLOC_HEADER_BYTES,
            checked_mul(
                checked_mul(touching, 2, "reconciliation contacts")?,
                CONTACT_STRIDE_BYTES,
                "contact events",
            )?,
            "contact events",
        )?;
        let impact_events = checked_add(
            ALLOC_HEADER_BYTES,
            checked_mul(
                u64::from(self.limits.max_impacts),
                IMPACT_STRIDE_BYTES,
                "impacts",
            )?,
            "impacts",
        )?;
        let owed = checked_add(
            ALLOC_HEADER_BYTES,
            checked_mul(entity_slots, 8, "owed record")?,
            "owed record",
        )?;
        checked_add_all(
            &[
                total,
                metas,
                impulses,
                touch_map,
                baseline_map,
                contact_events,
                impact_events,
                owed,
            ],
            "image bytes",
        )
    }

    fn delta_bytes(&self, image: u64) -> Result<u64, StepError> {
        match self.delta_bound {
            RollbackDeltaBound::FullImage => Ok(image),
            RollbackDeltaBound::Unproven(_) => Err(StepError::Invalid("rollback delta bound")),
            RollbackDeltaBound::Proven {
                changed_bodies_per_tick,
                changed_colliders_per_tick,
                changed_joints_per_tick,
                changed_manifolds_per_tick,
                changed_touching_per_tick,
                touches_all_entities,
                reconciles_cold_baseline,
            } => {
                if u64::from(changed_bodies_per_tick) > u64::from(self.limits.max_bodies)
                    || u64::from(changed_colliders_per_tick) > u64::from(self.limits.max_colliders)
                    || u64::from(changed_joints_per_tick) > u64::from(self.limits.max_joints)
                    || u64::from(changed_manifolds_per_tick) > u64::from(self.limits.max_manifolds)
                    || u64::from(changed_touching_per_tick)
                        > u64::from(self.limits.max_touching_pairs)
                {
                    return Err(StepError::Invalid("rollback delta bound"));
                }
                let page_rows = u64::from(self.page_rows);
                let entity_slots = u64::from(self.session_entity_slots);
                let addr_pages = entity_slots.div_ceil(page_rows);
                let b = u64::from(self.limits.max_bodies);
                let c = u64::from(self.limits.max_colliders);
                let j = u64::from(self.limits.max_joints);
                let changed_b = if touches_all_entities {
                    b
                } else {
                    u64::from(changed_bodies_per_tick)
                };
                let changed_c = if touches_all_entities {
                    c
                } else {
                    u64::from(changed_colliders_per_tick)
                };
                let changed_j = if touches_all_entities {
                    j
                } else {
                    u64::from(changed_joints_per_tick)
                };
                let changed_bc = changed_b.max(changed_c);
                let mut total = FIXED_RESOURCE_BYTES;
                let mut add_col =
                    |row_bytes: u64, max_live: u64, changed: u64| -> Result<(), StepError> {
                        // A checkpoint clones Table::slots even if zero rows change.
                        let slots = checked_add(
                            checked_mul(addr_pages, TABLE_SLOT_BYTES, "delta table slots")?,
                            ALLOC_HEADER_BYTES,
                            "delta table slots",
                        )?;
                        let occupied = max_live.min(addr_pages);
                        let copied = occupied.min(changed);
                        let pages_bytes = if copied == 0 {
                            0
                        } else {
                            let payload = component_page_payload_bytes(row_bytes, 4, page_rows)?;
                            let marks = checked_mul(page_rows, 8, "delta marks")?;
                            let per_page = checked_add_all(
                                &[payload, marks, ALLOC_HEADER_BYTES * 2],
                                "delta page",
                            )?;
                            checked_mul(copied, per_page, "delta pages")?
                        };
                        total = checked_add_all(&[total, slots, pages_bytes], "column delta")?;
                        Ok(())
                    };
                if self.charge_transform {
                    add_col(40, entity_slots, changed_bc)?;
                }
                let (cols, count) = self.tier_column_rows(changed_b, changed_c, changed_j);
                for &(row_bytes, max_live, changed) in &cols[..count] {
                    add_col(row_bytes, max_live, changed)?;
                }
                let (meta_stride, imp_stride) = match self.tier {
                    RollbackTier::Planar => (52u64, 40u64),
                    RollbackTier::Spatial => (72u64, 72u64),
                };
                let manifolds = u64::from(self.limits.max_manifolds);
                let row_hwm = u64::from(self.session_map_row_slots);
                let changed_m = u64::from(changed_manifolds_per_tick);
                let metas = map_delta_bytes(24, meta_stride, manifolds, row_hwm, changed_m)?;
                let impulses = map_delta_bytes(24, imp_stride, manifolds, row_hwm, changed_m)?;
                let touching = u64::from(self.limits.max_touching_pairs);
                let changed_t = u64::from(changed_touching_per_tick);
                let touch = map_delta_bytes(16, 0, touching, 0, changed_t)?;
                let event_pairs = if reconciles_cold_baseline {
                    checked_mul(touching, 2, "reconciliation contacts")?
                } else {
                    checked_mul(changed_t, 2, "touching contacts")?
                };
                let contacts = checked_mul(event_pairs, CONTACT_STRIDE_BYTES, "contact delta")?;
                let impacts = checked_mul(
                    u64::from(self.limits.max_impacts),
                    IMPACT_STRIDE_BYTES,
                    "impact delta",
                )?;
                let delta = checked_add_all(
                    &[total, metas, impulses, touch, contacts, impacts],
                    "delta bytes",
                )?;
                Ok(delta.min(image))
            }
        }
    }

    /// Validate the rollback profile against `physics_retained_byte_budget` at installation.
    pub fn validate(&self) -> Result<RollbackReservation, StepError> {
        let image_bytes = self.image_bytes()?;
        let delta_bytes = self.delta_bytes(image_bytes)?;
        let w = u64::from(self.checkpoint_window);
        let total_bytes = match self.delta_bound {
            RollbackDeltaBound::FullImage => {
                let snapshots = checked_add(w, 1, "rollback window")?;
                checked_mul(snapshots, image_bytes, "rollback reservation")?
            }
            _ => checked_add(
                image_bytes,
                checked_mul(w, delta_bytes, "rollback window delta")?,
                "rollback reservation",
            )?,
        };
        capacity(
            "physics_retained_byte_budget",
            total_bytes,
            self.physics_retained_byte_budget,
        )?;
        Ok(RollbackReservation {
            image_bytes,
            delta_bytes,
            total_bytes,
        })
    }

    /// Validate a monotonically increased capacity configuration against the retained byte budget.
    pub fn validate_limit_increase(
        &self,
        next_limits: Limits,
        next_entity_slots: u32,
        next_map_row_slots: u32,
    ) -> Result<(Self, RollbackReservation), StepError> {
        let decreased = next_limits.max_bodies < self.limits.max_bodies
            || next_limits.max_colliders < self.limits.max_colliders
            || next_limits.max_active_pairs < self.limits.max_active_pairs
            || next_limits.max_manifolds < self.limits.max_manifolds
            || next_limits.max_touching_pairs < self.limits.max_touching_pairs
            || next_limits.max_joints < self.limits.max_joints
            || next_limits.max_substeps < self.limits.max_substeps
            || next_limits.max_iterations < self.limits.max_iterations
            || next_limits.max_relaxation_iterations < self.limits.max_relaxation_iterations
            || next_limits.max_constraint_rows < self.limits.max_constraint_rows
            || next_limits.max_ccd_advances < self.limits.max_ccd_advances
            || next_limits.max_impacts < self.limits.max_impacts
            || next_limits.max_scratch_bytes < self.limits.max_scratch_bytes
            || next_limits.max_entity_slots < self.limits.max_entity_slots
            || next_limits.max_map_row_slots < self.limits.max_map_row_slots
            || next_limits.rebuild_keys_per_tick < self.limits.rebuild_keys_per_tick
            || next_entity_slots < self.session_entity_slots
            || next_map_row_slots < self.session_map_row_slots;
        if decreased {
            return Err(StepError::Invalid("rollback limit decrease"));
        }
        let updated = Self {
            limits: next_limits,
            session_entity_slots: next_entity_slots,
            session_map_row_slots: next_map_row_slots,
            ..*self
        };
        let reservation = updated.validate()?;
        Ok((updated, reservation))
    }
}
