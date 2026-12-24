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

/// Dirección de propagación por defecto de la luz direccional (D59/D63).
pub const DEFAULT_LIGHT_DIR: Vec3 = Vec3::new(0.4, -1.0, 0.3);

/// Matriz vista-proyección ortográfica de una luz direccional que encaja una
/// caja envolvente del mundo (`min`, `max`)
///
/// - `light_dir` es la dirección de **propagación** de la luz (como en
///   `DirectionalLight`): la luz "mira" hacia ahí. Se normaliza; si es nula o no
///   finita se usa `DEFAULT_LIGHT_DIR`.
/// - La vista es `look_at_rh` desde el lado iluminado y la proyección es la
///   ortográfica de la misma convención que la cámara principal (D47:
///   `directx`, Y-up NDC, z de clip en [0,1]).
/// - Si la luz es paralela al vector auxiliar (dirección (0,-1,0) exacta) se usa
///   X como "arriba" para evitar NaN.
/// - Determinista: misma entrada, misma matriz (operaciones en orden fijo).
pub fn light_view_proj(light_dir: Vec3, bounds: (Vec3, Vec3)) -> Mat4 {
    let (min, max) = bounds;
    let dir = if light_dir.is_finite() && light_dir.length_squared() > 1e-12 {
        light_dir.normalize()
    } else {
        DEFAULT_LIGHT_DIR.normalize()
    };
    // Arriba auxiliar: Y salvo que la luz sea casi vertical.
    let up = if dir.dot(Vec3::Y).abs() > 0.999 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let center = (min + max) * 0.5;
    let radius = (max - min).length() * 0.5;
    // Ojo en el lado contrario a la propagación, lo bastante lejos para que la
    // caja quede delante (z de vista negativa con look_at_rh).
    let eye = center - dir * (radius + 1.0);
    let view = camera::rh::view::look_at_mat4(eye, center, up);
    light_view_proj_from_view(view, bounds)
}

/// Construye la proyección ortográfica que ajusta la caja de la escena
/// al clip space, a partir de la vista. Parte compartida por
/// [`light_view_proj`] y [`light_view_proj_at`].
fn light_view_proj_from_view(view: Mat4, bounds: (Vec3, Vec3)) -> Mat4 {
    let (min, max) = bounds;
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for i in 0..8u8 {
        let corner = Vec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        );
        let v = view.transform_point3(corner);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    // Margen proporcional al tamaño de la caja (mínimo 0.1) para que ninguna
    // cara caiga justo en el plano de recorte y para evitar rects degenerados.
    let margin = ((max - min).length() * 0.05).max(0.1);
    let near = (-hi.z - margin).max(1e-4);
    let far = (-lo.z + margin).max(near + 1e-3);
    let proj = camera::rh::proj::directx::orthographic(
        lo.x - margin,
        hi.x + margin,
        lo.y - margin,
        hi.y + margin,
        near,
        far,
    );
    proj * view
}

/// Matriz de luz para una luz de punto/foco: como [`light_view_proj`],
/// pero el ojo está en `light_pos` (la posición real de la luz), de
/// modo que el mapa de sombras captura la geometría entre la luz y
/// el resto de la escena (una pared deja de "pasar" la luz).
pub fn light_view_proj_at(light_pos: Vec3, bounds: (Vec3, Vec3)) -> Mat4 {
    let (min, max) = bounds;
    let center = (min + max) * 0.5;
    let to_center = center - light_pos;
    // Si la luz coincide con el centro de la caja no hay dirección hacia
    // ella; se usa -Z (la convención de mirada del motor) para no generar NaN.
    let forward = if to_center.length_squared() > 1e-12 {
        to_center.normalize()
    } else {
        Vec3::NEG_Z
    };
    // Arriba auxiliar: Y salvo que la mirada sea casi vertical.
    let up = if forward.dot(Vec3::Y).abs() > 0.999 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let view = camera::rh::view::look_at_mat4(light_pos, light_pos + forward, up);
    light_view_proj_from_view(view, bounds)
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
            if (got - want).length() > 1e-5 {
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

#[cfg(test)]
mod light_view_proj_tests {
    use super::*;

    fn corners(min: Vec3, max: Vec3) -> Vec<Vec3> {
        (0..8u8)
            .map(|i| {
                Vec3::new(
                    if i & 1 == 0 { min.x } else { max.x },
                    if i & 2 == 0 { min.y } else { max.y },
                    if i & 4 == 0 { min.z } else { max.z },
                )
            })
            .collect()
    }

    fn check_inside(light_dir: Vec3, bounds: (Vec3, Vec3)) {
        let m = light_view_proj(light_dir, bounds);
        for corner in corners(bounds.0, bounds.1) {
            let clip = m.transform_point3(corner);
            assert!(
                (-1.0..=1.0).contains(&clip.x) && (-1.0..=1.0).contains(&clip.y),
                "esquina {corner:?} fuera de xy: {clip:?} (dir {light_dir:?})"
            );
            assert!(
                (0.0..=1.0).contains(&clip.z),
                "esquina {corner:?} fuera de z: {clip:?} (dir {light_dir:?})"
            );
        }
    }

    /// (i) Las 8 esquinas caen dentro del volumen de clip con la dirección por
    /// defecto, otra oblicua y la vertical exacta.
    #[test]
    fn box_corners_fit_in_clip_space() {
        let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
        check_inside(DEFAULT_LIGHT_DIR, bounds);
        check_inside(Vec3::new(-2.0, -1.0, 0.5), bounds);
        check_inside(Vec3::new(0.0, -1.0, 0.0), bounds);
    }

    /// (ii) El caso degenerado (luz vertical exacta y caja de un punto) no da NaN.
    #[test]
    fn degenerate_cases_have_no_nan() {
        for (dir, bounds) in [
            (Vec3::new(0.0, -1.0, 0.0), (Vec3::ZERO, Vec3::ZERO)),
            (Vec3::new(0.0, 1.0, 0.0), (Vec3::ONE, Vec3::ONE)),
            (Vec3::ZERO, (Vec3::splat(-1.0), Vec3::splat(1.0))),
        ] {
            let m = light_view_proj(dir, bounds);
            for value in m.to_cols_array() {
                assert!(value.is_finite(), "NaN/inf en {m:?} (dir {dir:?})");
            }
        }
    }

    /// (iii) Más cerca de la luz implica menor z de clip.
    #[test]
    fn closer_to_the_light_has_smaller_depth() {
        let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
        let dir = DEFAULT_LIGHT_DIR.normalize();
        let m = light_view_proj(dir, bounds);
        let center = (bounds.0 + bounds.1) * 0.5;
        let closer = center - dir * 1.0;
        let farther = center + dir * 1.0;
        let z = |p: Vec3| m.transform_point3(p).z;
        assert!(
            z(closer) < z(farther),
            "cerca {} vs lejos {}",
            z(closer),
            z(farther)
        );
    }

    /// (iv) Misma entrada, misma matriz.
    #[test]
    fn same_input_same_matrix() {
        let bounds = (Vec3::new(-1.0, -2.0, -3.0), Vec3::new(4.0, 5.0, 6.0));
        let a = light_view_proj(DEFAULT_LIGHT_DIR, bounds);
        let b = light_view_proj(DEFAULT_LIGHT_DIR, bounds);
        assert_eq!(a, b);
    }

    /// (v) `light_view_proj_at` produce una matriz finita para
    /// posiciones de ojo dentro y fuera de la caja. (El ajuste
    /// ortográfico no garantiza que las esquinas caigan dentro del
    /// volumen de clip para ojos cercanos; el shader tolera uv fuera
    /// del mapa.)
    #[test]
    fn light_view_proj_at_has_no_nan() {
        let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
        for pos in [
            Vec3::ZERO,
            (bounds.0 + bounds.1) * 0.5,
            Vec3::new(0.0, 2.0, 4.0),
            Vec3::new(0.0, 50.0, 0.0),
            Vec3::new(100.0, 50.0, 100.0),
        ] {
            let m = light_view_proj_at(pos, bounds);
            for value in m.to_cols_array() {
                assert!(value.is_finite(), "NaN/inf en {m:?} (pos {pos:?})");
            }
        }
    }

    /// (vi) La matriz con el ojo en la posición de la luz depende de
    /// esa posición; misma entrada, misma matriz.
    #[test]
    fn light_view_proj_at_depends_on_light_pos() {
        let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
        let a = light_view_proj_at(Vec3::ZERO, bounds);
        let b = light_view_proj_at(Vec3::new(1.0, 1.0, 1.0), bounds);
        assert_ne!(a, b);
        assert_eq!(a, light_view_proj_at(Vec3::ZERO, bounds));
    }

    /// (vii) El ojo de `light_view_proj_at` es la posición de la luz:
    /// un punto más cerca del ojo (mismo rayo) tiene menor z de clip
    /// que un punto más lejos.
    #[test]
    fn closer_to_the_light_pos_has_smaller_depth() {
        let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
        let light_pos = Vec3::new(0.0, 1.0, 1.0);
        let m = light_view_proj_at(light_pos, bounds);
        let center = (bounds.0 + bounds.1) * 0.5;
        let dir_to_center = (center - light_pos).normalize();
        let near_pt = light_pos + dir_to_center * 0.5;
        let far_pt = light_pos + dir_to_center * 1.5;
        let z = |p: Vec3| m.transform_point3(p).z;
        assert!(
            z(near_pt) < z(far_pt),
            "cerca {} vs lejos {}",
            z(near_pt),
            z(far_pt)
        );
    }
}
