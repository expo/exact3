//! Camera rigs (LLP 1183.000 F3, C3; LLP 1183 D10): state owned by a view, stepped
//! once a tick against the world as a [`Read`], producing a [`Shot`].
//!
//! # A rig cannot write the world
//!
//! ```compile_fail,E0277
//! use exact_game_camera::{Rig, RigTick, Shot};
//! use exact_game_core::{math::Pose, Camera, Lens, Read, Transform};
//! struct Bad;
//! impl Rig for Bad {
//!     fn step(&mut self, w: &Read, _: &RigTick) -> Shot {
//!         for (_, mut t) in w.query::<&mut Transform>().iter() { t.0.translation.x += 1.0; }
//!         Shot::new(Camera::new(Pose::IDENTITY, Lens::orthographic(10.0)), false, false)
//!     }
//!     fn cut(&mut self) {}
//!     fn clone_rig(&self) -> Box<dyn Rig> { Box::new(Bad) }
//! }
//! ```
//!
//! Reading the world pose compiles:
//!
//! ```
//! use exact_game_camera::{Rig, RigTick, Shot};
//! use exact_game_core::{math::Pose, Camera, Lens, Read, WorldPose};
//! struct Good;
//! impl Rig for Good {
//!     fn step(&mut self, w: &Read, _: &RigTick) -> Shot {
//!         let p = w.query::<&WorldPose>().iter().next().map_or(Pose::IDENTITY, |(e, p)| w.admit_world_pose(e, p));
//!         Shot::new(Camera::new(p, Lens::orthographic(10.0)), false, false)
//!     }
//!     fn cut(&mut self) {}
//!     fn clone_rig(&self) -> Box<dyn Rig> { Box::new(Good) }
//! }
//! ```
#![forbid(unsafe_code)]

mod blend;
mod director;
mod follow;
mod frame;
mod math;
mod orbit;
mod refusal;
mod shake;

pub use blend::Blend;
pub use director::Director;
pub use follow::{Bounds, Follow};
pub use frame::Frame;
pub use math::{look_rotation, safe_rect};
pub use orbit::{Clearance, Orbit};
pub use shake::Shake;

use exact_game_core::Camera;
pub use exact_game_core::{Rig, RigTick, Shot};

/// Seeded faults used by tests to verify that checks refuse broken behaviour.
#[cfg(debug_assertions)]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraFault {
    IgnoreDeadZone,
    BoundsOnCenter,
    BoundsUnrotated,
    IgnoreClearance,
    ClearanceWrongSegment,
    FrameWholeView,
    FrameBreaksLimit,
    FrameWalksTwice,
    FrameSkipsUnchanged,
    StatefulShake,
    ShakeEmptyStepsInner,
    ShakeEmptySkipsCut,
    BlendLongArc,
    BlendSkipsFrom,
    BlendInterruptDropsRunning,
    ZeroBlendSkipsReset,
    CutSkipsReset,
    CloneSharesMotion,
    CloneSharesClearance,
    DirectorSkipsInactive,
    DirectorStickyCut,
    DirectorNestsBlends,
    DirectorSwitchJumps,
    DropCut,
    DropMoving,
    SnapBelowResolution,
    StepPastAim,
}

#[derive(Clone)]
pub(crate) struct Hook<M> {
    #[cfg(debug_assertions)]
    fault: Option<CameraFault>,
    #[cfg(debug_assertions)]
    shared: Option<std::sync::Arc<std::sync::Mutex<M>>>,
    #[cfg(not(debug_assertions))]
    _m: core::marker::PhantomData<fn() -> M>,
}

impl<M> Default for Hook<M> {
    fn default() -> Self {
        #[cfg(debug_assertions)]
        return Self {
            fault: None,
            shared: None,
        };
        #[cfg(not(debug_assertions))]
        Self {
            _m: core::marker::PhantomData,
        }
    }
}

impl<M: Clone> Hook<M> {
    #[cfg(debug_assertions)]
    pub(crate) fn set(&mut self, f: CameraFault, m: &M) {
        self.fault = Some(f);
        if f == CameraFault::CloneSharesMotion {
            self.shared = Some(std::sync::Arc::new(std::sync::Mutex::new(m.clone())));
        }
    }
    #[cfg(debug_assertions)]
    pub(crate) fn is(&self, f: CameraFault) -> bool {
        self.fault == Some(f)
    }
    pub(crate) fn pull(&self, _m: &mut M) {
        #[cfg(debug_assertions)]
        if let Some(sh) = &self.shared {
            *_m = sh.lock().unwrap().clone();
        }
    }
    pub(crate) fn push(&self, _m: &M) {
        #[cfg(debug_assertions)]
        if let Some(sh) = &self.shared {
            *sh.lock().unwrap() = _m.clone();
        }
    }
    pub(crate) fn unshared(&self) -> Self {
        #[cfg(debug_assertions)]
        return Self {
            fault: self.fault,
            shared: None,
        };
        #[cfg(not(debug_assertions))]
        Self::default()
    }
    pub(crate) fn shot(&self, camera: Camera, cut: bool, moving: bool) -> Shot {
        #[cfg(debug_assertions)]
        let (cut, moving) = (
            cut && !self.is(CameraFault::DropCut),
            moving && !self.is(CameraFault::DropMoving),
        );
        Shot::new(camera, cut, moving)
    }
}

#[cfg(debug_assertions)]
macro_rules! is_fault {
    ($s:expr, $v:ident) => {
        $s.h.is(crate::CameraFault::$v)
    };
}
#[cfg(not(debug_assertions))]
macro_rules! is_fault {
    ($s:expr, $v:ident) => {
        false
    };
}
macro_rules! seeded_fn {
    () => {
        #[cfg(debug_assertions)]
        #[doc(hidden)]
        pub fn seeded(mut self, fault: crate::CameraFault) -> Self {
            self.h.set(fault, &self.m);
            self
        }
    };
}
macro_rules! rig_impl {
    ($T:ty) => {
        impl crate::Rig for $T {
            fn step(&mut self, w: &exact_game_core::Read, at: &crate::RigTick) -> crate::Shot {
                self.h.pull(&mut self.m);
                let s = self.step_inner(w, at);
                self.h.push(&self.m);
                s
            }
            fn cut(&mut self) {
                self.h.pull(&mut self.m);
                self.cut_inner();
                self.h.push(&self.m);
            }
            fn clone_rig(&self) -> Box<dyn crate::Rig> {
                Box::new(self.clone())
            }
        }
    };
}
pub(crate) use {is_fault, rig_impl, seeded_fn};
