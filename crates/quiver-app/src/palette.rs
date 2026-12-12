//! Set colours. Stored as `#rrggbb` strings in the set.

/// Colour name and hex value offered in the editor.
pub const SWATCHES: [(&str, &str); 6] = [
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Yellow", "#ffc53d"),
    ("Green", "#30a46c"),
    ("Blue", "#0090ff"),
    ("Purple", "#8e4ec6"),
];

use freya::prelude::*;

/// A small round marker in the set's colour, or `fallback` when it has none
/// or it does not parse.
pub fn dot(hex: Option<&str>, fallback: Color) -> impl IntoElement {
    let color = hex.and_then(Color::from_hex).unwrap_or(fallback);
    rect()
        .width(Size::px(10.))
        .height(Size::px(10.))
        .corner_radius(5.)
        .background(color)
}
