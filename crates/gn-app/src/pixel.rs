//! Conversión lineal → sRGB para verificar el color del clear capturado.

/// Color de clear en espacio lineal (el que recibe Vulkan).
pub const CLEAR_LINEAR: [f32; 3] = [0.39, 0.58, 0.93];

/// Codifica un valor lineal a sRGB de 8 bits (estándar IEC 61966-2-1).
pub fn linear_to_srgb_8bit(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let srgb = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
}

/// RGBA esperado en el PNG para el clear actual.
pub fn expected_clear_pixel() -> [u8; 4] {
    [
        linear_to_srgb_8bit(CLEAR_LINEAR[0]),
        linear_to_srgb_8bit(CLEAR_LINEAR[1]),
        linear_to_srgb_8bit(CLEAR_LINEAR[2]),
        255,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_lineal_a_srgb() {
        assert_eq!(linear_to_srgb_8bit(0.0), 0);
        assert_eq!(linear_to_srgb_8bit(1.0), 255);
        assert_eq!(linear_to_srgb_8bit(0.5), 188);
        let expected = expected_clear_pixel();
        assert_eq!(expected.len(), 4);
        assert_eq!(expected[3], 255);
    }
}
