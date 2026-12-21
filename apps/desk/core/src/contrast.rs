//! Text colour by contrast, from the view crate's theme colours.

use flinttrade_view::theme::Rgba;

/// Whichever of `light` and `dark` reads better on `ground`, by WCAG contrast.
#[must_use]
pub fn readable_on(ground: Rgba, light: Rgba, dark: Rgba) -> Rgba {
    if light.contrast(ground) >= dark.contrast(ground) {
        light
    } else {
        dark
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::rgb;

    #[test]
    fn readable_text_is_picked_by_contrast() {
        let (light, dark) = (rgb(0xf2f5f7), rgb(0x121212));
        assert_eq!(readable_on(rgb(0x04b488), light, dark), dark);
        assert_eq!(readable_on(rgb(0x060809), light, dark), light);
    }
}
