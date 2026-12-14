//! WCAG 2.x contrast math.

use crate::Rgb;

fn channel(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Relative luminance as defined by WCAG.
pub fn relative_luminance(color: Rgb) -> f64 {
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// Contrast ratio between two colors, from 1.0 to 21.0.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_on_white_is_21() {
        let r = contrast_ratio(Rgb::hex(0x000000), Rgb::hex(0xffffff));
        assert!((r - 21.0).abs() < 1e-9);
    }

    #[test]
    fn same_color_is_1() {
        let c = Rgb::hex(0xff9985);
        assert!((contrast_ratio(c, c) - 1.0).abs() < 1e-9);
    }
}
