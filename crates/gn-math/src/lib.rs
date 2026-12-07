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
/// Normaliza antes de alinear, de modo que la dirección effective es siempre
/// `dir.normalize()`, también para vectores no unitarios. Devuelve `None` si el
/// vector es nulo o no finito.
pub fn light_rotation_from_dir(dir: Vec3) -> Option<Quat> {
    if dir == Vec3::ZERO || !dir.is_finite() {
        return None;
    }
    Some(Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize()))
}

#[cfg(test)]
mod light_rotation_tests {
    use super::*;

    /// Antes de 4a.4 esta entrada colapsaba a (0,-1,0) por no normalizar
    /// (pitch = asin(-1) = -π/2). El arreglo debe conservar la componente X/Z.
    #[test]
    fn non_unit_dir_keeps_direction() {
        let rot =
            light_rotation_from_dir(Vec3::new(0.4, -1.0, 0.3)).expect("vector finito y no nulo");
        let got = rot * Vec3::NEG_Z;
        let want = Vec3::new(0.4, -1.0, 0.3).normalize();
        assert!((got - want).length() <= 1e-5, "got={got:?} want={want:?}");
    }

    #[test]
    fn zero_and_non_finite_are_rejected() {
        assert!(light_rotation_from_dir(Vec3::ZERO).is_none());
        assert!(light_rotation_from_dir(Vec3::splat(f32::NAN)).is_none());
        assert!(light_rotation_from_dir(Vec3::splat(f32::INFINITY)).is_none());
    }

    #[test]
    fn rotation_aligns_neg_z_with_normalized_dir() {
        let cases = [
            (0.4, -1.0, 0.3),
            (1.0, -1.0, 0.0),
            (-1.0, -1.0, 0.0),
            (0.0, 0.0, -1.0),
            (0.0, 0.0, 1.0),
            (-1.0, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
            (0.0, -1.0, 0.0),
            (0.0, 1.0, -1.0),
            (0.3, 0.5, -0.7),
            (2.0, -2.0, 2.0),
        ];
        let mut failures = Vec::new();
        for (x, y, z) in cases {
            let dir = Vec3::new(x, y, z);
            let Some(rot) = light_rotation_from_dir(dir) else {
                failures.push(format!("({x},{y},{z}) -> None"));
                continue;
            };
            let got = rot * Vec3::NEG_Z;
            let want = dir.normalize();
            if !((got - want).length() <= 1e-5) {
                failures.push(format!(
                    "({x},{y},{z}) -> ({:.5},{:.5},{:.5}) != ({:.5},{:.5},{:.5})",
                    got.x, got.y, got.z, want.x, want.y, want.z
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "direcciones mal alineadas: {}",
            failures.join(" | ")
        );
    }
}
