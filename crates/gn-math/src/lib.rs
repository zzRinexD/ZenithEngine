//! Matemáticas del motor.
//!
//! Usamos `glam` como implementación y lo reexportamos desde aquí. El resto
//! del motor depende solamente de `gn-math`, así que podemos cambiar la
//! implementación sin tocar los demás crates. No escribimos matemáticas
//! propias: `glam` está bien probado, es rápido y usa SIMD cuando puede.

pub use glam::*;

/// Alias de conveniencia: matrix/vector en column-major, igual que Vulkan.
pub type Mat4f = Mat4;
pub type Vec3f = Vec3;
pub type Vec4f = Vec4;

/// Rotación de una entidad de luz: su -Z local queda alineado con `dir`.
///
/// Réplica exacta del cálculo previo a 4a.4 (yaw con `atan2`, pitch con `asin`
/// sin normalizar). Devuelve `None` si el vector es nulo o no finito.
pub fn light_rotation_from_dir(dir: Vec3) -> Option<Quat> {
    if dir == Vec3::ZERO || !dir.is_finite() {
        return None;
    }
    let yaw = (-dir.x).atan2(-dir.z);
    let pitch = dir.y.asin();
    Some(Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch))
}

#[cfg(test)]
mod light_rotation_tests {
    use super::*;

    #[test]
    fn legacy_conversion_is_preserved() {
        let rot =
            light_rotation_from_dir(Vec3::new(0.4, -1.0, 0.3)).expect("vector finito y no nulo");
        let yaw = (-0.4_f32).atan2(-0.3);
        let pitch = (-1.0_f32).asin();
        assert_eq!(
            rot,
            Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch)
        );
        assert_eq!(rot * Vec3::NEG_Z, Vec3::new(0.0, -1.0, 0.0));
    }

    #[test]
    fn zero_and_non_finite_are_rejected() {
        assert!(light_rotation_from_dir(Vec3::ZERO).is_none());
        assert!(light_rotation_from_dir(Vec3::splat(f32::NAN)).is_none());
        assert!(light_rotation_from_dir(Vec3::splat(f32::INFINITY)).is_none());
    }
}
