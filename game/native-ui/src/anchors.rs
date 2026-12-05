//! Host-neutral 3D world-anchor projection for split content/placement native
//! callouts (LLP 1183.016 V4).
//!
//! Contract UI on `exactSurface` owns callout content and intrinsic size at
//! state-change rate (zero layout commits when only the camera moves, respecting
//! LLP 1187.000 A3). Per-frame placement projects world positions into a compact
//! [`AnchorTable`] so native views update only their origin/visibility.

/// One world-space anchor projected into viewport points.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectedAnchor {
    pub id: String,
    /// Horizontal position in logical viewport points from the top-left origin.
    pub screen_x: f32,
    /// Vertical position in logical viewport points from the top-left origin.
    pub screen_y: f32,
    /// Normalized clip depth (`0.0..=1.0` inside view frustum).
    pub ndc_z: f32,
    /// True when in front of the camera and inside the viewport rectangle.
    pub visible: bool,
}

/// Column-major 4x4 matrix (`[col0, col1, col2, col3]`) multiplying `[x, y, z, 1]`.
pub fn project_world_anchor(
    id: impl Into<String>,
    world_pos: [f32; 3],
    view_proj: [f32; 16],
    viewport: [f32; 2],
) -> ProjectedAnchor {
    let [x, y, z] = world_pos;
    let cx = view_proj[0] * x + view_proj[4] * y + view_proj[8] * z + view_proj[12];
    let cy = view_proj[1] * x + view_proj[5] * y + view_proj[9] * z + view_proj[13];
    let cz = view_proj[2] * x + view_proj[6] * y + view_proj[10] * z + view_proj[14];
    let cw = view_proj[3] * x + view_proj[7] * y + view_proj[11] * z + view_proj[15];

    if !cw.is_finite() || cw <= 1e-5 {
        return ProjectedAnchor {
            id: id.into(),
            screen_x: -10_000.0,
            screen_y: -10_000.0,
            ndc_z: 1.0,
            visible: false,
        };
    }
    let ndc_x = cx / cw;
    let ndc_y = cy / cw;
    let ndc_z = cz / cw;
    let screen_x = (ndc_x * 0.5 + 0.5) * viewport[0];
    let screen_y = (0.5 - ndc_y * 0.5) * viewport[1];
    let visible = (-1.0..=1.0).contains(&ndc_x)
        && (-1.0..=1.0).contains(&ndc_y)
        && (0.0..=1.0).contains(&ndc_z);

    ProjectedAnchor {
        id: id.into(),
        screen_x,
        screen_y,
        ndc_z,
        visible,
    }
}

/// Compact per-frame placement table decoupled from Contract UI content commits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorTable {
    pub frame_index: u64,
    pub anchors: Vec<ProjectedAnchor>,
}

impl AnchorTable {
    pub fn project_all<'a>(
        frame_index: u64,
        world_anchors: impl IntoIterator<Item = (&'a str, [f32; 3])>,
        view_proj: [f32; 16],
        viewport: [f32; 2],
    ) -> Self {
        let anchors = world_anchors
            .into_iter()
            .map(|(id, pos)| project_world_anchor(id, pos, view_proj, viewport))
            .collect();
        Self {
            frame_index,
            anchors,
        }
    }

    pub fn get(&self, id: &str) -> Option<&ProjectedAnchor> {
        self.anchors.iter().find(|a| a.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContractSession, MonospaceMeasurer};

    fn ortho_view_proj(cam_x: f32, cam_y: f32) -> [f32; 16] {
        // Maps [-10..10] x [-10..10] x [0..10] to NDC [-1..1] x [-1..1] x [0..1].
        [
            0.1,
            0.0,
            0.0,
            0.0,
            0.0,
            0.1,
            0.0,
            0.0,
            0.0,
            0.0,
            0.1,
            0.0,
            -cam_x * 0.1,
            -cam_y * 0.1,
            0.0,
            1.0,
        ]
    }

    #[test]
    fn projects_center_edges_and_culls_behind_camera() {
        let vp = [1280.0, 800.0];
        let mat = ortho_view_proj(0.0, 0.0);

        let center = project_world_anchor("plant", [0.0, 0.0, 5.0], mat, vp);
        assert!(center.visible);
        assert!((center.screen_x - 640.0).abs() < 1e-3);
        assert!((center.screen_y - 400.0).abs() < 1e-3);

        let off = project_world_anchor("far", [25.0, 0.0, 5.0], mat, vp);
        assert!(!off.visible);

        // Perspective-style behind-camera w <= 0 must be culled cleanly.
        let mut persp = mat;
        persp[11] = -1.0; // w = -z + 1 -> behind camera for z = 5
        let behind = project_world_anchor("behind", [0.0, 0.0, 5.0], persp, vp);
        assert!(!behind.visible);
    }

    #[test]
    fn scripted_camera_sweep_moves_anchors_with_zero_contract_commits() {
        let contract_src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/plant-life/app.contract"
        ))
        .expect("read plant-life app.contract");
        let mut session = ContractSession::boot(
            "world",
            &contract_src,
            Box::new(MonospaceMeasurer::default()),
            [1280.0, 800.0],
        )
        .unwrap();
        let initial_json = r#"{"coins":100,"earned":0,"bag":0,"bagValue":0,"harvested":0,"water":8,"waterMax":8,"food":4,"foodMax":6,"size":1,"expandCost":50,"canExpand":true,"orders":0,"ordersTotal":3,"carried":0,"plants":1,"fruit":0,"ripe":0,"mutated":0,"skyUntilS":120,"restockS":90,"heldKind":0,"heldCount":1,"look":0,"closeup":false,"overview":false,"smooth":true,"orderKind":0,"orderCount":1,"orderBonus":10,"orderReady":false,"ordersDone":false,"canAct":true,"waterReady":true,"refillReady":false,"feedReady":true,"bagPage":1,"bagPages":1,"bagPrevFirst":0,"bagNextFirst":0,"timeLabel":"09:00","sky":"Clear","heldName":"Radish","lookName":"Day","orderName":"Radish","prompt":"Water","hint":"","note":"","shop":[],"bagRows":[],"marketRows":[]}"#;
        assert!(session.set_world_record(initial_json).unwrap());

        // Sweep the camera across 30 frames: anchor coordinates track smoothly
        // while Contract UI commits 0 times because state did not change.
        let mut prev_x = f32::INFINITY;
        for frame in 0..30_u64 {
            let cam_x = -4.0 + frame as f32 * 0.25;
            let table = AnchorTable::project_all(
                frame,
                [("radish-0", [0.0, 1.0, 3.0])],
                ortho_view_proj(cam_x, 0.0),
                [1280.0, 800.0],
            );
            let a = table.get("radish-0").unwrap();
            assert!(a.visible);
            assert!(a.screen_x < prev_x, "anchor must pan monotonically left");
            prev_x = a.screen_x;
            // Re-submitting unchanged world record commits nothing (LLP 1187.000 A3).
            assert!(!session.set_world_record(initial_json).unwrap());
        }
    }
}
