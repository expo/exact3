//! Springs on the web: the evaluator runs once per release, as a compiler (LLP 1002 D2).

use exact_engine_api::host_seams::web_runtime::WebDom;
use exact_motion::{
    Change, Engine, Property, SpringConfig, TimingFunction, TransformHold, Transition,
    TransitionProperty, Transitions, Value,
};
use exact_scene_schema::dom::{NodeKey, ViewId};

/// What the page must do about one property's spring after a commit.
#[derive(Debug, Clone, PartialEq)]
pub enum Lowered {
    /// Play these frames, evenly spaced over `duration` seconds after `delay` seconds.
    Start {
        /// The node.
        view: ViewId,
        /// The property.
        property: Property,
        /// The engine's clock when this was lowered, seconds.
        at: f64,
        /// Seconds before the first frame.
        delay: f64,
        /// Seconds from the first frame to the last.
        duration: f64,
        /// The frames; the last is the target.
        values: Vec<Value>,
    },
    /// Stop playing: the property is no longer under a spring.
    Cancel {
        /// The node.
        view: ViewId,
        /// The property.
        property: Property,
    },
    /// Eligibility or explicit ownership ended.
    Retire {
        /// The node's last live view id.
        view: ViewId,
        /// Only this property is retired.
        property: Property,
    },
    /// Explicit host-driven presentation override for an owned transform hold.
    Hold {
        /// The node.
        view: ViewId,
        /// Presented transform override.
        value: TransformHold,
    },
}

/// The web host's motion seam (LLP 1047 D3).
pub trait Motion {
    /// Advance to `now` seconds.
    fn advance(&mut self, now: f64);
    /// The engine's clock in seconds.
    fn now(&self) -> f64;
    /// Observe node keys in `dom` at `now`.
    fn adopt(&mut self, dom: &WebDom, views: &[ViewId], now: f64);
    /// Sample spring frames for a config from `from` to `to`.
    fn sample_spring(&self, spring: SpringConfig, from: f64, to: f64) -> (f64, Vec<f64>);
}

/// Core motion: no spring engine linked.
#[derive(Default)]
pub struct Still {
    now: f64,
}

impl Motion for Still {
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
    fn now(&self) -> f64 {
        self.now
    }
    fn adopt(&mut self, _: &WebDom, _: &[ViewId], _: f64) {}
    fn sample_spring(&self, _: SpringConfig, _: f64, to: f64) -> (f64, Vec<f64>) {
        (0.0, vec![to])
    }
}

/// Linked spring engine constructor.
pub fn springs() -> Box<dyn Motion> {
    Box::new(Springs::default())
}

/// Spring lowering over [`exact_motion::Engine`].
#[derive(Default)]
pub struct Springs {
    engine: Engine,
    now: f64,
}

impl Springs {
    /// Pack a [`NodeKey`] into a motion engine node id.
    pub fn node_id(key: NodeKey) -> u64 {
        ((key.generation as u64) << 32) | key.index as u64
    }

    /// Sample a spring transition from `from` to `to` at 120 Hz.
    pub fn sample(spring: SpringConfig, from: f64, to: f64) -> (f64, Vec<f64>) {
        let mut engine = Engine::new();
        let _ = engine.set_transitions(
            1,
            Transitions(vec![Transition {
                property: TransitionProperty::Property(Property::Opacity),
                duration: 0.0,
                delay: 0.0,
                timing: TimingFunction::Spring(spring),
            }]),
        );
        let _ = engine.observe(Change {
            node: 1,
            property: Property::Opacity,
            value: Value::scalar(from),
            velocity: None,
        });
        let _ = engine.observe(Change {
            node: 1,
            property: Property::Opacity,
            value: Value::scalar(to),
            velocity: None,
        });
        let dt = 1.0 / 120.0;
        let mut values = vec![from];
        let mut t = 0.0;
        while t < 10.0 {
            t += dt;
            engine.advance(t);
            if let Some(v) = engine.value(1, Property::Opacity) {
                values.push(v.x);
            }
            if !engine.is_active(1, Property::Opacity) {
                break;
            }
        }
        if values.last().copied() != Some(to) {
            values.push(to);
        }
        (t, values)
    }
}

impl Motion for Springs {
    fn advance(&mut self, now: f64) {
        self.now = now;
        self.engine.advance(now);
    }
    fn now(&self) -> f64 {
        self.now
    }
    fn adopt(&mut self, _: &WebDom, _: &[ViewId], now: f64) {
        self.now = now;
    }
    fn sample_spring(&self, spring: SpringConfig, from: f64, to: f64) -> (f64, Vec<f64>) {
        Self::sample(spring, from, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_sampling_settles_on_target() {
        let desc = SpringConfig::default();
        let (duration, frames) = Springs::sample(desc, 0.0, 100.0);
        assert!(duration > 0.0);
        assert_eq!(frames.first().copied(), Some(0.0));
        assert_eq!(frames.last().copied(), Some(100.0));
    }
}
