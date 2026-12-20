//! Quiver's look: always dark, in the logo's colours (docs/brand.md).

use freya::prelude::*;

/// The logo's colours, as in docs/brand.md.
pub mod brand {
    use freya::prelude::Color;

    /// The icon's tile.
    pub const TILE: Color = Color::from_rgb(0x18, 0x18, 0x1b);
    /// The quiver's opening.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only in the icon; the theme doesn't use it")
    )]
    pub const OPENING: Color = Color::from_rgb(0xed, 0xe6, 0xd6);
    pub const RED: Color = Color::from_rgb(0xff, 0x3d, 0x2e);
    pub const YELLOW: Color = Color::from_rgb(0xff, 0xc4, 0x00);
    pub const CYAN: Color = Color::from_rgb(0x00, 0xd2, 0xff);
}

/// The accent: the logo's cyan, for filled buttons, outline text and focus.
pub const ACCENT: Color = brand::CYAN;

/// The theme the app always uses, whatever the OS prefers. Built on Freya's
/// dark theme, so component themes keep resolving through the colour roles.
/// Neutrals are built on the logo's tile; states use the logo's arrows.
pub fn quiver_theme() -> Theme {
    let mut theme = dark_theme();
    theme.name = "quiver";
    let colors = &mut theme.colors;
    // `dark_theme` swaps in the OS accent; Quiver keeps its own.
    colors.primary = ACCENT;
    // A toggled switch's track and a filled button's focus ring.
    colors.secondary = Color::from_rgb(0, 112, 138);
    // Filled-button hover.
    colors.tertiary = Color::from_rgb(102, 224, 255);
    colors.error = brand::RED;
    colors.warning = brand::YELLOW;
    colors.info = ACCENT;
    // A step below the tile, so the sidebar and the logo stand on it.
    colors.background = Color::from_rgb(16, 16, 18);
    // Sidebar.
    colors.surface_primary = brand::TILE;
    // Button hover.
    colors.surface_secondary = Color::from_rgb(48, 48, 54);
    // Buttons and inputs; flat-button hover.
    colors.surface_tertiary = Color::from_rgb(34, 34, 38);
    colors.border = Color::from_rgb(46, 46, 52);
    colors.border_focus = ACCENT;
    colors.border_disabled = Color::from_rgb(36, 36, 40);
    colors.text_primary = Color::from_rgb(236, 236, 238);
    colors.text_secondary = Color::from_rgb(154, 155, 161);
    colors.text_placeholder = Color::from_rgb(110, 111, 117);
    // Text on the cyan: white is too faint there.
    colors.text_inverse = brand::TILE;
    colors.text_highlight = ACCENT;
    colors.focus = Color::from_rgb(18, 52, 62);
    colors.active = Color::from_rgb(40, 40, 45);
    colors.disabled = Color::from_rgb(30, 30, 34);
    theme
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use freya_testing::prelude::*;

    use super::*;

    /// Builds the theme inside a render: `dark_theme` reads the OS accent
    /// from Freya's context.
    fn colors() -> ColorsSheet {
        let built = Rc::new(RefCell::new(None));
        let render = {
            let built = built.clone();
            move || {
                *built.borrow_mut() = Some(quiver_theme().colors);
                rect().into_element()
            }
        };
        let (mut runner, ()) = TestingRunner::new(render, (100., 100.).into(), |_| {}, 1.0);
        runner.sync_and_update();
        built.take().expect("rendered")
    }

    /// Relative luminance, 0 (black) to 1 (white).
    fn luminance(color: Color) -> f32 {
        let channel = |c: u8| {
            let c = c as f32 / 255.;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    /// WCAG contrast ratio between two colours.
    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn is_dark_with_readable_text() {
        let colors = colors();

        assert!(luminance(colors.background) < 0.02, "dark background");
        assert!(luminance(colors.surface_primary) < 0.05, "dark sidebar");
        assert!(contrast(colors.text_primary, colors.background) >= 7.);
        assert!(contrast(colors.text_secondary, colors.background) >= 4.5);
    }

    #[test]
    fn keeps_the_quiver_accent_whatever_the_os_accent() {
        let colors = colors();

        assert_eq!(colors.primary, ACCENT);
    }

    #[test]
    fn the_accent_is_the_logo_cyan_with_dark_text_on_it() {
        let colors = colors();

        assert_eq!(colors.primary, brand::CYAN);
        assert_eq!(colors.border_focus, brand::CYAN);
        assert_eq!(colors.text_highlight, brand::CYAN);
        // Filled buttons, and their hover.
        assert!(contrast(colors.text_inverse, colors.primary) >= 7.);
        assert!(contrast(colors.text_inverse, colors.tertiary) >= 7.);
        // Outline buttons and links: cyan text on the window.
        assert!(contrast(colors.primary, colors.background) >= 7.);
        // A toggled switch's track and a filled button's focus ring: seen on
        // the window, and around the cyan.
        assert!(contrast(colors.secondary, colors.background) >= 3.);
        assert!(contrast(colors.primary, colors.secondary) >= 3.);
    }

    #[test]
    fn the_surfaces_are_built_on_the_logo_tile() {
        let colors = colors();

        assert_eq!(colors.surface_primary, brand::TILE);
        assert!(luminance(colors.background) < luminance(brand::TILE));
        assert!(luminance(colors.surface_tertiary) > luminance(brand::TILE));
    }

    #[test]
    fn errors_and_warnings_use_the_logo_red_and_yellow() {
        let colors = colors();

        assert_eq!(colors.error, brand::RED);
        assert_eq!(colors.warning, brand::YELLOW);
        for surface in [colors.background, colors.surface_primary] {
            assert!(contrast(colors.error, surface) >= 4.5);
            assert!(contrast(colors.warning, surface) >= 4.5);
        }
    }
}
