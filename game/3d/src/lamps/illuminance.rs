use super::{Lamp, Spot};
use exact_game_core::math::{cos, sqrt, Vec3};

impl Lamp {
    /// Unoccluded linear RGB illuminance in lux on a surface with unit `normal`.
    /// Pass `hit - light_position` in metres as `offset`. The result is zero at
    /// the light and at or beyond its range. Below one centimetre, attenuation
    /// uses one centimetre and the incident direction still uses the true distance.
    ///
    /// For a diffuse [bounce patch](crate::BouncePatch), multiply each channel
    /// by the surface's diffuse reflectance and divide by π to get radiance.
    pub fn illuminance(self, offset: Vec3, normal: Vec3) -> [f32; 3] {
        self.sample(offset, normal, |_| 1.0)
    }

    fn sample(self, offset: Vec3, normal: Vec3, cone: impl FnOnce(Vec3) -> f32) -> [f32; 3] {
        let d2 = offset.length_squared();
        let r2 = self.range * self.range;
        if d2 == 0.0 || d2 >= r2 {
            return [0.0; 3];
        }
        let ray = offset / sqrt(d2);
        let ratio = d2 / r2;
        let window = 1.0 - ratio * ratio;
        let weight = window * window / d2.max(0.0001);
        let incident = (-ray.dot(normal)).max(0.0);
        let scale = weight * incident * cone(ray);
        self.colour.map(|c| c * self.intensity * scale)
    }
}

impl Spot {
    /// Like [`Lamp::illuminance`], with falloff around the outward unit `axis`
    /// (the light's rotated −Z). If both cone cosines round to the same value,
    /// the light cuts off sharply below that cosine.
    ///
    /// ```
    /// use exact_game_3d::Spot;
    /// use exact_game_core::math::Vec3;
    ///
    /// let light = Spot::new([1.0; 3], 16.0, 4.0, 0.3, 0.7);
    /// let position = Vec3::Y * 2.0;
    /// let hit = Vec3::ZERO;
    /// let lux = light.illuminance(hit - position, -Vec3::Y, Vec3::Y);
    /// assert_eq!(lux, [3.515625; 3]);
    /// ```
    pub fn illuminance(self, offset: Vec3, axis: Vec3, normal: Vec3) -> [f32; 3] {
        self.lamp.sample(offset, normal, |ray| {
            let outer = cos(self.outer).max(0.0);
            let inner = cos(self.inner);
            let cosine = axis.dot(ray);
            if inner <= outer {
                return if cosine >= inner { 1.0 } else { 0.0 };
            }
            let t = ((cosine - outer) / (inner - outer)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        })
    }
}
