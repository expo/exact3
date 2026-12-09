//! Procedural prairie architecture and hero props for the Approaching Storm showcase
//! built purely with `exact-game-mesh-gen` and grounded on `RoadProfile::elevation`.

use exact_game_3d::{AlphaMode, Material, MaterialId, Shape, ShapeId, Solids};
use exact_game_core::math::Vec3;
use exact_game_mesh_gen::{linear_rgba, MeshBuilder};
use exact_game_terrain::RoadProfile;

/// Shape catalogue indices registered on `Solids`.
pub const FARMHOUSE_WALLS: ShapeId = ShapeId(0);
pub const FARMHOUSE_ROOF: ShapeId = ShapeId(1);
pub const FARMHOUSE_WINDOWS: ShapeId = ShapeId(2);
pub const FARMHOUSE_DOOR: ShapeId = ShapeId(3);
pub const BARN_WALLS: ShapeId = ShapeId(4);
pub const BARN_ROOF: ShapeId = ShapeId(5);
pub const WINDMILL: ShapeId = ShapeId(6);
pub const UTILITY_POLES: ShapeId = ShapeId(7);
pub const POWER_LINES: ShapeId = ShapeId(8);
pub const FENCE_POSTS: ShapeId = ShapeId(9);
pub const FENCE_WIRES: ShapeId = ShapeId(10);
pub const MAILBOX: ShapeId = ShapeId(11);
pub const CHIMES_POST: ShapeId = ShapeId(12);
pub const CHIMES_TUBES: ShapeId = ShapeId(13);
pub const TREE_TRUNKS: ShapeId = ShapeId(14);
pub const TREE_CANOPIES: ShapeId = ShapeId(15);
pub const BARN_TRIM: ShapeId = ShapeId(16);
pub const FARMHOUSE_DIM_WINDOWS: ShapeId = ShapeId(17);

/// Material catalogue indices registered on `Solids`.
pub const MAT_CLAPBOARD: MaterialId = MaterialId(0);
pub const MAT_SLATE_ROOF: MaterialId = MaterialId(1);
pub const MAT_WARM_WINDOW: MaterialId = MaterialId(2);
pub const MAT_BARN_RED: MaterialId = MaterialId(3);
pub const MAT_GALVANIZED: MaterialId = MaterialId(4);
pub const MAT_TIMBER_DARK: MaterialId = MaterialId(5);
pub const MAT_WIRE_DARK: MaterialId = MaterialId(6);
pub const MAT_MAILBOX_WHITE: MaterialId = MaterialId(7);
pub const MAT_SILVER_CHIME: MaterialId = MaterialId(8);
pub const MAT_TREE_FOLIAGE: MaterialId = MaterialId(9);
pub const MAT_DIM_GLASS: MaterialId = MaterialId(10);

/// Registers all procedural materials and shapes on `solids`, grounded to `road`.
pub fn populate_solids(solids: &mut Solids, road: &RoadProfile) {
    solids.material(Material::new([0.84, 0.82, 0.78]).roughness(0.76)); // 0: weathered white clapboard
    solids.material(Material::new([0.09, 0.10, 0.12]).roughness(0.84)); // 1: dark charcoal slate roof
    solids.material(
        Material::new([1.0, 0.78, 0.42])
            .roughness(0.15)
            .emissive([58_000.0, 32_000.0, 11_500.0]),
    ); // 2: glowing warm amber interior farmhouse windows
    solids.material(Material::new([0.36, 0.042, 0.038]).roughness(0.74)); // 3: weathered barn red
    solids.material(
        Material::new([0.66, 0.68, 0.72])
            .metallic(0.84)
            .roughness(0.32),
    ); // 4: galvanized windmill steel
    solids.material(Material::new([0.13, 0.092, 0.065]).roughness(0.88)); // 5: dark weathered timber
    solids.material(
        Material::new([0.05, 0.048, 0.048])
            .metallic(0.42)
            .roughness(0.55),
    ); // 6: dark power & fence wire
    solids.material(Material::new([0.86, 0.86, 0.84]).roughness(0.36)); // 7: painted steel mailbox
    solids.material(
        Material::new([0.94, 0.96, 0.99])
            .metallic(0.96)
            .roughness(0.12),
    ); // 8: polished silver chimes
    let mut foliage_mat = Material::new([0.14, 0.18, 0.07]).roughness(0.82);
    foliage_mat.alpha = AlphaMode::Opaque;
    solids.material(foliage_mat); // 9: deep dark-olive prairie tree foliage with sunlit tips
    solids.material(
        Material::new([0.07, 0.09, 0.13])
            .roughness(0.18)
            .metallic(0.15),
    ); // 10: dark reflective unlit panes

    let (fh_walls, fh_roof, fh_windows, fh_door, fh_dim) = build_farmhouse(road);
    let (barn_walls, barn_roof, barn_trim) = build_barn(road);
    let windmill = build_windmill(road);
    let (poles, lines) = build_utility_line(road);
    let (posts, wires) = build_fences(road);
    let mailbox = build_mailbox(road);
    let (chimes_post, chimes_tubes) = build_wind_chimes(road);
    let (trunks, canopies) = build_trees(road);

    for shape in [
        fh_walls,
        fh_roof,
        fh_windows,
        fh_door,
        barn_walls,
        barn_roof,
        windmill,
        poles,
        lines,
        posts,
        wires,
        mailbox,
        chimes_post,
        chimes_tubes,
        trunks,
        canopies,
        barn_trim,
        fh_dim,
    ] {
        solids.shape(shape);
    }
}

fn build_farmhouse(road: &RoadProfile) -> (Shape, Shape, Shape, Shape, Shape) {
    let cx = -18.0;
    let cz = -38.0;
    let gy = road.elevation(cx, cz) - 0.15;

    let white = linear_rgba(0.96, 0.95, 0.93, 1.0);
    let trim = linear_rgba(0.76, 0.74, 0.72, 1.0);
    let shutter = linear_rgba(0.14, 0.15, 0.18, 1.0);
    let foundation = linear_rgba(0.32, 0.30, 0.28, 1.0);
    let roof_col = linear_rgba(0.86, 0.88, 0.94, 1.0);
    let brick = linear_rgba(0.48, 0.18, 0.13, 1.0);
    let glow = linear_rgba(1.0, 0.95, 0.82, 1.0);
    let door_red = linear_rgba(0.94, 0.14, 0.10, 1.0);

    let mut walls = MeshBuilder::new();
    // Stone foundation + two-story main clapboard body.
    walls.add_box(
        Vec3::new(cx, gy + 0.32, cz),
        Vec3::new(5.0, 0.34, 3.4),
        foundation,
    );
    walls.add_box(
        Vec3::new(cx, gy + 3.45, cz),
        Vec3::new(4.9, 2.85, 3.3),
        white,
    );
    for row in 0..9 {
        let y = gy + 0.9 + row as f32 * 0.62;
        walls.add_box(
            Vec3::new(cx, y, cz + 3.31),
            Vec3::new(4.92, 0.035, 0.025),
            trim,
        );
    }
    for sx in [-4.88, 4.88] {
        walls.add_box(
            Vec3::new(cx + sx, gy + 3.45, cz + 3.28),
            Vec3::new(0.14, 2.85, 0.08),
            trim,
        );
        walls.add_box(
            Vec3::new(cx + sx, gy + 3.45, cz - 3.28),
            Vec3::new(0.14, 2.85, 0.08),
            trim,
        );
    }
    // Front porch deck, steps, and 4 slender columns cleanly framing the red door & glowing windows.
    walls.add_box(
        Vec3::new(cx, gy + 0.34, cz + 4.05),
        Vec3::new(4.85, 0.16, 0.95),
        trim,
    );
    walls.add_box(
        Vec3::new(cx, gy + 0.16, cz + 4.95),
        Vec3::new(1.3, 0.16, 0.32),
        foundation,
    );
    for px in [-4.55, -2.05, 2.15, 4.55] {
        walls.add_box(
            Vec3::new(cx + px, gy + 1.68, cz + 4.76),
            Vec3::new(0.085, 1.25, 0.085),
            white,
        );
    }
    // Dark window shutters + crisp frames & thin muntin crossbars strictly in front of the glowing glass!
    for &wx in &[-3.2, -1.1, 1.1, 3.2] {
        walls.add_box(
            Vec3::new(cx + wx, gy + 4.65, cz + 3.32),
            Vec3::new(0.58, 0.80, 0.03),
            trim,
        );
        for sx in [-0.72, 0.72] {
            walls.add_box(
                Vec3::new(cx + wx + sx, gy + 4.65, cz + 3.34),
                Vec3::new(0.15, 0.78, 0.03),
                shutter,
            );
        }
        walls.add_box(
            Vec3::new(cx + wx, gy + 4.65, cz + 3.43),
            Vec3::new(0.032, 0.72, 0.015),
            trim,
        );
        walls.add_box(
            Vec3::new(cx + wx, gy + 4.65, cz + 3.43),
            Vec3::new(0.50, 0.032, 0.015),
            trim,
        );
    }
    for &wx in &[-3.2, -1.1, 3.2] {
        walls.add_box(
            Vec3::new(cx + wx, gy + 1.95, cz + 3.32),
            Vec3::new(0.58, 0.82, 0.03),
            trim,
        );
        for sx in [-0.72, 0.72] {
            walls.add_box(
                Vec3::new(cx + wx + sx, gy + 1.95, cz + 3.34),
                Vec3::new(0.15, 0.80, 0.03),
                shutter,
            );
        }
        walls.add_box(
            Vec3::new(cx + wx, gy + 1.95, cz + 3.43),
            Vec3::new(0.032, 0.74, 0.015),
            trim,
        );
        walls.add_box(
            Vec3::new(cx + wx, gy + 1.95, cz + 3.43),
            Vec3::new(0.50, 0.032, 0.015),
            trim,
        );
    }
    for wy in [1.95, 4.65] {
        for wz in [-1.2, 1.2] {
            walls.add_box(
                Vec3::new(cx + 4.92, gy + wy, cz + wz),
                Vec3::new(0.03, 0.78, 0.56),
                trim,
            );
        }
    }

    let mut roof = MeshBuilder::new();
    roof.add_gabled_roof(Vec3::new(cx, gy + 6.29, cz), 9.9, 6.7, 2.75, 0.44, roof_col);
    roof.add_oriented_box(
        Vec3::new(cx, gy + 3.04, cz + 4.15),
        Vec3::new(4.98, 0.09, 1.08),
        0.0,
        0.22,
        0.0,
        roof_col,
    );
    roof.add_box(
        Vec3::new(cx - 2.4, gy + 8.35, cz - 0.8),
        Vec3::new(0.45, 1.35, 0.45),
        brick,
    );

    let mut windows = MeshBuilder::new();
    let mut dim_windows = MeshBuilder::new();
    let dark_pane = linear_rgba(0.65, 0.78, 0.95, 1.0);
    // Warm amber lived-in glow in lower rooms & select upper rooms; reflective twilight glass in dark rooms!
    for &wx in &[-1.1, 3.2] {
        windows.add_box(
            Vec3::new(cx + wx, gy + 4.65, cz + 3.39),
            Vec3::new(0.48, 0.70, 0.028),
            glow,
        );
    }
    for &wx in &[-3.2, 1.1] {
        dim_windows.add_box(
            Vec3::new(cx + wx, gy + 4.65, cz + 3.39),
            Vec3::new(0.48, 0.70, 0.028),
            dark_pane,
        );
    }
    for &wx in &[-3.2, -1.1, 3.2] {
        windows.add_box(
            Vec3::new(cx + wx, gy + 1.95, cz + 3.39),
            Vec3::new(0.48, 0.72, 0.028),
            glow,
        );
    }
    for wz in [-1.2, 1.2] {
        windows.add_box(
            Vec3::new(cx + 4.97, gy + 1.95, cz + wz),
            Vec3::new(0.028, 0.66, 0.46),
            glow,
        );
        dim_windows.add_box(
            Vec3::new(cx + 4.97, gy + 4.65, cz + wz),
            Vec3::new(0.028, 0.66, 0.46),
            dark_pane,
        );
    }
    // Dark recessed hayloft window inside red barn's white hayloft frame!
    let bcx = 23.6;
    let bcz = -45.0;
    let bgy = road.elevation(bcx, bcz) - 0.15;
    dim_windows.add_box(
        Vec3::new(bcx, bgy + 6.15, bcz + 5.46),
        Vec3::new(0.95, 0.54, 0.04),
        dark_pane,
    );

    let mut door = MeshBuilder::new();
    door.add_box(
        Vec3::new(cx + 1.1, gy + 1.65, cz + 3.35),
        Vec3::new(0.56, 1.15, 0.05),
        door_red,
    );

    (
        walls.finish().unwrap(),
        roof.finish().unwrap(),
        windows.finish().unwrap(),
        door.finish().unwrap(),
        dim_windows.finish().unwrap(),
    )
}

fn build_barn(road: &RoadProfile) -> (Shape, Shape, Shape) {
    let cx = 23.6;
    let cz = -45.0;
    let gy = road.elevation(cx, cz) - 0.15;

    let red = linear_rgba(0.95, 0.88, 0.88, 1.0);
    let red_rib = linear_rgba(0.72, 0.65, 0.65, 1.0);
    let white_trim = linear_rgba(0.96, 0.95, 0.92, 1.0);
    let roof_col = linear_rgba(0.48, 0.45, 0.44, 1.0);

    let mut walls = MeshBuilder::new();
    walls.add_box(Vec3::new(cx, gy + 2.45, cz), Vec3::new(4.6, 2.45, 5.4), red);
    // Subtle vertical red board-and-batten siding ribs on front (+Z) and left (-X) faces.
    for i in -4..=4 {
        let bx = cx + i as f32 * 1.05;
        walls.add_box(
            Vec3::new(bx, gy + 2.45, cz + 5.41),
            Vec3::new(0.05, 2.42, 0.025),
            red_rib,
        );
    }

    // Crisp WHITE X-braced sliding barn doors, corner boards, and hayloft frame (rendered with MAT_CLAPBOARD!).
    let mut trim = MeshBuilder::new();
    trim.add_box(
        Vec3::new(cx, gy + 1.85, cz + 5.46),
        Vec3::new(2.05, 0.14, 0.06),
        white_trim,
    );
    trim.add_box(
        Vec3::new(cx, gy + 3.55, cz + 5.46),
        Vec3::new(2.05, 0.14, 0.06),
        white_trim,
    );
    for sx in [-1.98, 0.0, 1.98] {
        trim.add_box(
            Vec3::new(cx + sx, gy + 1.85, cz + 5.46),
            Vec3::new(0.14, 1.75, 0.06),
            white_trim,
        );
    }
    trim.add_oriented_box(
        Vec3::new(cx - 0.99, gy + 1.85, cz + 5.48),
        Vec3::new(0.10, 1.82, 0.05),
        0.0,
        0.0,
        0.52,
        white_trim,
    );
    trim.add_oriented_box(
        Vec3::new(cx + 0.99, gy + 1.85, cz + 5.48),
        Vec3::new(0.10, 1.82, 0.05),
        0.0,
        0.0,
        -0.52,
        white_trim,
    );
    for sx in [-4.58, 4.58] {
        trim.add_box(
            Vec3::new(cx + sx, gy + 2.45, cz + 5.44),
            Vec3::new(0.15, 2.45, 0.08),
            white_trim,
        );
    }
    // White hayloft door frame & X-brace under the arched roof peak.
    trim.add_box(
        Vec3::new(cx, gy + 5.55, cz + 5.48),
        Vec3::new(1.12, 0.11, 0.06),
        white_trim,
    );
    trim.add_box(
        Vec3::new(cx, gy + 6.75, cz + 5.48),
        Vec3::new(1.12, 0.11, 0.06),
        white_trim,
    );
    for sx in [-1.06, 1.06] {
        trim.add_box(
            Vec3::new(cx + sx, gy + 6.15, cz + 5.48),
            Vec3::new(0.11, 0.65, 0.06),
            white_trim,
        );
    }

    let mut roof = MeshBuilder::new();
    roof.add_arched_roof(Vec3::new(cx, gy + 4.88, cz), 9.5, 11.2, 3.3, 12, roof_col);

    (
        walls.finish().unwrap(),
        roof.finish().unwrap(),
        trim.finish().unwrap(),
    )
}

fn build_windmill(road: &RoadProfile) -> Shape {
    let cx = 14.8;
    let cz = -39.5;
    let gy = road.elevation(cx, cz) - 0.1;
    let h = 13.8;
    let steel = linear_rgba(0.92, 0.93, 0.96, 1.0);
    let blade = linear_rgba(0.84, 0.87, 0.92, 1.0);

    let mut b = MeshBuilder::new();
    let base_r = 1.65;
    let top_r = 0.34;
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let leg_pt = |c: (f32, f32), t: f32| -> Vec3 {
        let r = base_r + (top_r - base_r) * t;
        Vec3::new(cx + c.0 * r, gy + h * t, cz + c.1 * r)
    };
    for c in corners {
        b.add_tapered_cylinder(leg_pt(c, 0.0), leg_pt(c, 1.0), 0.085, 0.055, 6, true, steel);
    }
    let levels = 5;
    for lv in 0..levels {
        let t0 = lv as f32 / levels as f32;
        let t1 = (lv + 1) as f32 / levels as f32;
        for f in 0..4 {
            let c0 = corners[f];
            let c1 = corners[(f + 1) % 4];
            let p00 = leg_pt(c0, t0);
            let p10 = leg_pt(c1, t0);
            let p01 = leg_pt(c0, t1);
            let p11 = leg_pt(c1, t1);
            b.add_tapered_cylinder(p01, p11, 0.042, 0.042, 5, false, steel);
            b.add_tapered_cylinder(p00, p11, 0.032, 0.032, 4, false, steel);
            b.add_tapered_cylinder(p10, p01, 0.032, 0.032, 4, false, steel);
        }
    }
    // Yaw turbine slightly into the storm wind (`-0.42 rad`) for richer 3D perspective!
    let yaw = -0.42f32;
    let rot_y = |v: Vec3| -> Vec3 {
        Vec3::new(
            v.x * yaw.cos() + v.z * yaw.sin(),
            v.y,
            -v.x * yaw.sin() + v.z * yaw.cos(),
        )
    };
    let head = Vec3::new(cx, gy + h + 0.55, cz);
    let hub = head + rot_y(Vec3::new(0.0, 0.0, 0.72));
    b.add_oriented_box(
        Vec3::new(cx, gy + h + 0.35, cz),
        Vec3::new(0.40, 0.30, 0.55),
        yaw,
        0.0,
        0.0,
        steel,
    );
    b.add_tapered_cylinder(
        head + rot_y(Vec3::new(0.0, 0.0, -0.55)),
        head + rot_y(Vec3::new(0.0, 0.0, 0.85)),
        0.09,
        0.09,
        8,
        true,
        steel,
    );
    let n_blades = 18;
    let wheel_r = 2.25;
    for i in 0..n_blades {
        let a0 = std::f32::consts::TAU * (i as f32 / n_blades as f32);
        let a1 = std::f32::consts::TAU * ((i + 1) as f32 / n_blades as f32);
        let dir = rot_y(Vec3::new(a0.cos(), a0.sin(), 0.0));
        let next = rot_y(Vec3::new(a1.cos(), a1.sin(), 0.0));
        b.add_tapered_cylinder(
            hub + dir * wheel_r,
            hub + next * wheel_r,
            0.034,
            0.034,
            4,
            false,
            steel,
        );
        b.add_tapered_cylinder(
            hub + dir * 0.68,
            hub + next * 0.68,
            0.028,
            0.028,
            4,
            false,
            steel,
        );
        let mid = hub + dir * 1.44;
        b.add_oriented_box(
            mid,
            Vec3::new(0.78, 0.14, 0.024),
            yaw + 0.25,
            0.0,
            a0,
            blade,
        );
    }
    b.add_tapered_cylinder(
        head + rot_y(Vec3::new(0.0, 0.0, -0.5)),
        head + rot_y(Vec3::new(0.0, 0.0, -2.7)),
        0.048,
        0.034,
        5,
        false,
        steel,
    );
    b.add_oriented_box(
        head + rot_y(Vec3::new(0.0, 0.15, -2.9)),
        Vec3::new(0.04, 0.64, 0.88),
        yaw,
        0.0,
        0.0,
        blade,
    );

    b.finish().unwrap()
}

fn build_utility_line(road: &RoadProfile) -> (Shape, Shape) {
    let wood = linear_rgba(0.95, 0.90, 0.84, 1.0);
    let insul = linear_rgba(0.68, 0.72, 0.76, 1.0);
    let xform = linear_rgba(0.55, 0.58, 0.60, 1.0);
    let wire_col = linear_rgba(0.75, 0.75, 0.75, 1.0);

    let mut poles = MeshBuilder::new();
    let mut lines = MeshBuilder::new();

    let pole_zs = [24.0, -7.5, -29.0, -52.0, -76.0, -102.0, -128.0];
    let pole_x = -5.1;
    let pole_h = 8.4;
    let cross_y_off = 7.55;
    let wire_xs = [-1.15, 0.0, 1.15];
    let mut anchor_pts: Vec<[Vec3; 3]> = Vec::new();

    for (idx, &z) in pole_zs.iter().enumerate() {
        let gy = road.elevation(pole_x, z) - 0.12;
        let lean_x = if idx == 1 {
            0.18
        } else {
            0.08 * ((idx as f32 * 1.7).sin())
        };
        let base = Vec3::new(pole_x, gy, z);
        let top = Vec3::new(pole_x + lean_x, gy + pole_h, z);
        if idx > 0 {
            poles.add_tapered_cylinder(base, top, 0.17, 0.11, 8, true, wood);
            let cy = gy + cross_y_off;
            let cx = pole_x + lean_x * (cross_y_off / pole_h);
            poles.add_box(Vec3::new(cx, cy, z), Vec3::new(1.38, 0.08, 0.08), wood);
            poles.add_tapered_cylinder(
                Vec3::new(cx, cy - 0.78, z),
                Vec3::new(cx - 0.68, cy - 0.04, z),
                0.025,
                0.025,
                4,
                false,
                insul,
            );
            poles.add_tapered_cylinder(
                Vec3::new(cx, cy - 0.78, z),
                Vec3::new(cx + 0.68, cy - 0.04, z),
                0.025,
                0.025,
                4,
                false,
                insul,
            );
            for &wx in &wire_xs {
                poles.add_tapered_cylinder(
                    Vec3::new(cx + wx, cy + 0.06, z),
                    Vec3::new(cx + wx, cy + 0.24, z),
                    0.055,
                    0.04,
                    6,
                    true,
                    insul,
                );
            }
            if idx == 1 {
                poles.add_tapered_cylinder(
                    Vec3::new(cx + 0.34, cy - 1.75, z + 0.12),
                    Vec3::new(cx + 0.34, cy - 0.95, z + 0.12),
                    0.22,
                    0.22,
                    10,
                    true,
                    xform,
                );
            }
        }
        let cy = gy + cross_y_off + 0.22;
        let cx = pole_x + lean_x * (cross_y_off / pole_h);
        anchor_pts.push([
            Vec3::new(cx + wire_xs[0], cy, z),
            Vec3::new(cx + wire_xs[1], cy, z),
            Vec3::new(cx + wire_xs[2], cy, z),
        ]);
    }

    for span in 0..(anchor_pts.len() - 1) {
        let mid_z = 0.5 * (pole_zs[span] + pole_zs[span + 1]);
        let dist_cam = (12.0 - mid_z).max(4.0);
        let radius = (0.017 + dist_cam * 0.00050).min(0.060);
        for (&p0, &p1) in anchor_pts[span].iter().zip(anchor_pts[span + 1].iter()) {
            lines.add_sagging_wire(p0, p1, 0.78, radius, 14, 5, wire_col);
        }
    }

    (poles.finish().unwrap(), lines.finish().unwrap())
}

fn build_fences(road: &RoadProfile) -> (Shape, Shape) {
    let wood = linear_rgba(0.92, 0.86, 0.78, 1.0);
    let wire_col = linear_rgba(0.68, 0.68, 0.70, 1.0);
    let mut posts = MeshBuilder::new();
    let mut wires = MeshBuilder::new();

    for side in [-1.0f32, 1.0f32] {
        let x = side * 3.85;
        let mut prev_top: Option<(Vec3, Vec3)> = None;
        let mut z = 11.5f32;
        let mut idx = 0u32;
        while z >= -118.0 {
            let gy = road.elevation(x, z) - 0.08;
            let lean_x = ((idx as f32 * 2.3 + side).sin()) * 0.06;
            let lean_z = ((idx as f32 * 3.1).cos()) * 0.04;
            let h = 1.24 + ((idx as f32 * 1.9).sin()) * 0.06;
            let base = Vec3::new(x, gy, z);
            let top = Vec3::new(x + lean_x, gy + h, z + lean_z);
            posts.add_tapered_cylinder(base, top, 0.068, 0.056, 6, true, wood);

            let w_hi = base + (top - base) * 0.84;
            let w_lo = base + (top - base) * 0.48;
            if let Some((p_hi, p_lo)) = prev_top {
                let dist_cam = (12.0 - z).max(3.0);
                let r = (0.0085 + dist_cam * 0.00030).min(0.030);
                wires.add_sagging_wire(p_hi, w_hi, 0.075, r, 6, 4, wire_col);
                wires.add_sagging_wire(p_lo, w_lo, 0.065, r, 6, 4, wire_col);
            }
            prev_top = Some((w_hi, w_lo));
            z -= 5.8;
            idx += 1;
        }
    }

    (posts.finish().unwrap(), wires.finish().unwrap())
}

fn build_mailbox(road: &RoadProfile) -> Shape {
    let x = 4.25;
    let z = -1.2;
    let gy = road.elevation(x, z) - 0.08;
    let post_col = linear_rgba(0.28, 0.22, 0.16, 1.0);
    let box_white = linear_rgba(0.96, 0.96, 0.95, 1.0);
    let flag_red = linear_rgba(0.88, 0.12, 0.08, 1.0);

    let mut b = MeshBuilder::new();
    b.add_box(
        Vec3::new(x, gy + 0.58, z),
        Vec3::new(0.055, 0.58, 0.055),
        post_col,
    );
    b.add_box(
        Vec3::new(x - 0.16, gy + 1.08, z),
        Vec3::new(0.26, 0.04, 0.055),
        post_col,
    );
    b.add_box(
        Vec3::new(x - 0.28, gy + 1.22, z),
        Vec3::new(0.24, 0.11, 0.13),
        box_white,
    );
    b.add_arched_roof(
        Vec3::new(x - 0.28, gy + 1.33, z),
        0.26,
        0.48,
        0.11,
        8,
        box_white,
    );
    b.add_box(
        Vec3::new(x - 0.24, gy + 1.35, z + 0.15),
        Vec3::new(0.03, 0.12, 0.018),
        flag_red,
    );
    b.finish().unwrap()
}

fn build_wind_chimes(road: &RoadProfile) -> (Shape, Shape) {
    let x = 3.24;
    let z = 6.38;
    let gy = road.elevation(x, z) - 0.1;
    let wood = linear_rgba(0.88, 0.80, 0.72, 1.0);
    let silver = linear_rgba(0.98, 0.99, 1.0, 1.0);

    let mut post = MeshBuilder::new();
    let base = Vec3::new(x, gy, z);
    let top = Vec3::new(x - 0.08, gy + 2.88, z);
    post.add_tapered_cylinder(base, top, 0.095, 0.08, 8, true, wood);
    let arm_start = Vec3::new(x - 0.06, gy + 2.58, z);
    let arm_end = Vec3::new(x - 0.72, gy + 2.60, z - 0.04);
    post.add_tapered_cylinder(arm_start, arm_end, 0.036, 0.03, 6, true, wood);
    let hang = Vec3::new(x - 0.56, gy + 2.38, z - 0.04);
    post.add_tapered_cylinder(
        hang + Vec3::new(0.0, 0.20, 0.0),
        hang,
        0.008,
        0.008,
        4,
        false,
        wood,
    );
    post.add_tapered_cylinder(
        hang - Vec3::new(0.0, 0.03, 0.0),
        hang + Vec3::new(0.0, 0.02, 0.0),
        0.09,
        0.09,
        10,
        true,
        wood,
    );
    post.add_oriented_box(
        hang + Vec3::new(0.14, -0.78, -0.06),
        Vec3::new(0.045, 0.08, 0.012),
        0.2,
        0.0,
        0.28,
        wood,
    );

    let mut tubes = MeshBuilder::new();
    let lengths = [0.46f32, 0.55, 0.64, 0.51, 0.42];
    for (i, &len) in lengths.iter().enumerate() {
        let ang = std::f32::consts::TAU * (i as f32 / lengths.len() as f32) + 0.3;
        let ox = ang.cos() * 0.062;
        let oz = ang.sin() * 0.062;
        let p_top = hang + Vec3::new(ox, -0.06, oz);
        let p_bot = p_top + Vec3::new(0.085 * len + 0.02 * (i as f32).sin(), -len, -0.04 * len);
        tubes.add_tapered_cylinder(
            hang + Vec3::new(ox, -0.01, oz),
            p_top,
            0.003,
            0.003,
            4,
            false,
            silver,
        );
        tubes.add_tapered_cylinder(p_top, p_bot, 0.014, 0.014, 8, true, silver);
    }

    (post.finish().unwrap(), tubes.finish().unwrap())
}

fn build_trees(road: &RoadProfile) -> (Shape, Shape) {
    let bark = linear_rgba(0.42, 0.36, 0.30, 1.0);
    let leaf_lo = linear_rgba(0.04, 0.06, 0.02, 1.0);
    let leaf_hi = linear_rgba(0.76, 0.66, 0.22, 1.0);

    let mut trunks = MeshBuilder::new();
    let mut canopies = MeshBuilder::new();

    type TreeSpec = (f32, f32, f32, f32, u32, [f32; 2], u32);
    // (x, z, trunk_height, canopy_radius, lobes, lean_xz, seed)
    let specs: [TreeSpec; 11] = [
        // Hero far-left foreground framing tree (grounded in left margin, clearing farmhouse roof cleanly!).
        (-11.8, -4.6, 3.6, 2.35, 26, [0.85, -0.22], 101),
        // Mid-left roadside prairie tree between farmhouse and tornado.
        (-7.4, -34.0, 4.4, 2.55, 24, [1.05, -0.35], 202),
        // Distant left windbreak hedgerow trees behind farmhouse & far-left horizon.
        (-28.5, -58.0, 5.2, 3.1, 14, [1.1, -0.3], 303),
        (-52.0, -96.0, 6.4, 4.5, 12, [1.2, -0.3], 505),
        (-36.0, -112.0, 5.8, 4.0, 12, [1.1, -0.3], 606),
        (-78.0, -124.0, 7.2, 5.4, 12, [1.1, -0.3], 909),
        // Right midground & distant hedgerow trees behind windmill, barn, and far-right horizon.
        (16.0, -49.5, 4.6, 2.75, 20, [0.95, -0.3], 404),
        (42.0, -96.0, 6.2, 4.4, 12, [1.1, -0.3], 707),
        (64.0, -112.0, 6.8, 4.8, 12, [1.0, -0.3], 808),
        (86.0, -122.0, 7.2, 5.4, 12, [1.0, -0.3], 910),
        (108.0, -128.0, 7.6, 5.8, 12, [1.0, -0.3], 911),
    ];

    for (x, z, th, rad, lobes, lean, seed) in specs {
        let gy = road.elevation(x, z) - 0.15;
        let base = Vec3::new(x, gy, z);
        let fork = Vec3::new(x + lean[0] * 0.24, gy + th * 0.52, z + lean[1] * 0.24);
        let crown_base = Vec3::new(x + lean[0] * 0.48, gy + th, z + lean[1] * 0.48);
        trunks.add_tapered_cylinder(base, fork, 0.26, 0.17, 7, true, bark);
        trunks.add_tapered_cylinder(fork, crown_base, 0.16, 0.07, 6, true, bark);
        for b_idx in 0..6 {
            let a = std::f32::consts::TAU * (b_idx as f32 / 6.0) + seed as f32 * 0.17;
            let limb_mid = fork
                + Vec3::new(
                    a.cos() * rad * 0.46 + lean[0] * 0.34,
                    th * 0.28 + (b_idx as f32 % 2.0) * 0.30,
                    a.sin() * rad * 0.46 + lean[1] * 0.34,
                );
            let limb_end = limb_mid
                + Vec3::new(
                    a.cos() * rad * 0.50 + lean[0] * 0.40,
                    th * 0.26,
                    a.sin() * rad * 0.50 + lean[1] * 0.40,
                );
            trunks.add_tapered_cylinder(fork, limb_mid, 0.10, 0.05, 5, true, bark);
            trunks.add_tapered_cylinder(limb_mid, limb_end, 0.05, 0.02, 4, true, bark);
            let twig_end = limb_mid
                + Vec3::new(
                    (a + 0.65).cos() * rad * 0.42 + lean[0] * 0.28,
                    th * 0.32,
                    (a + 0.65).sin() * rad * 0.42 + lean[1] * 0.28,
                );
            trunks.add_tapered_cylinder(limb_mid, twig_end, 0.042, 0.016, 4, true, bark);
        }
        canopies.add_foliage_cluster(
            crown_base + Vec3::new(0.0, rad * 0.12, 0.0),
            rad,
            lobes,
            lean,
            seed,
            leaf_lo,
            leaf_hi,
        );
    }

    (trunks.finish().unwrap(), canopies.finish().unwrap())
}
