//! Quiver's look: always dark, with its own accent.

use freya::prelude::*;

/// Quiver blue, used for filled buttons, outline text and focus.
pub const ACCENT: Color = Color::from_rgb(91, 141, 239);

/// The theme the app always uses, whatever the OS prefers. Built on Freya's
/// dark theme, so component themes keep resolving through the colour roles.
pub fn quiver_theme() -> Theme {
    let mut theme = dark_theme();
    theme.name = "quiver";
    let colors = &mut theme.colors;
    // `dark_theme` swaps in the OS accent; Quiver keeps its own.
    colors.primary = ACCENT;
    colors.secondary = Color::from_rgb(170, 196, 247);
    colors.tertiary = Color::from_rgb(70, 112, 196);
    colors.background = Color::from_rgb(17, 18, 20);
    // Sidebar.
    colors.surface_primary = Color::from_rgb(26, 27, 30);
    // Button hover.
    colors.surface_secondary = Color::from_rgb(50, 52, 58);
    // Buttons and inputs; flat-button hover.
    colors.surface_tertiary = Color::from_rgb(36, 37, 42);
    colors.border = Color::from_rgb(48, 50, 56);
    colors.border_focus = ACCENT;
    colors.border_disabled = Color::from_rgb(38, 39, 44);
    colors.text_primary = Color::from_rgb(236, 236, 238);
    colors.text_secondary = Color::from_rgb(154, 155, 161);
    colors.text_placeholder = Color::from_rgb(110, 111, 117);
    colors.text_inverse = Color::WHITE;
    colors.text_highlight = ACCENT;
    colors.focus = Color::from_rgb(52, 60, 80);
    colors.active = Color::from_rgb(44, 46, 52);
    colors.disabled = Color::from_rgb(34, 35, 39);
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
        assert!(contrast(colors.text_inverse, colors.primary) >= 3.);
    }
}
