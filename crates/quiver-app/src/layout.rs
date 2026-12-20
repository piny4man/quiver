//! Spacing every screen shares, so the editor, the sidebar and the sync
//! settings line up. Use these instead of numbers in `spacing`, `padding`
//! and `margin`.

use freya::prelude::*;

/// A title over its caption.
pub const GAP_TIGHT: f32 = 2.;
/// Rows of a list; a field over its hint.
pub const GAP_SMALL: f32 = 4.;
/// Controls side by side.
pub const GAP: f32 = 8.;
/// Blocks of one screen.
pub const GAP_SECTION: f32 = 12.;
/// Large items that stand alone, such as the welcome screen's.
pub const GAP_LARGE: f32 = 16.;

/// Around a whole pane.
pub const PAGE_PADDING: f32 = 16.;
/// Inside the sidebar and boxed notes.
pub const PANEL_PADDING: f32 = 12.;

/// Width of the captions on the left of form rows.
pub const LABEL_WIDTH: f32 = 64.;

/// A caption on the left and the field on the right.
pub fn field_row(text: &str, color: Color, field: impl IntoElement) -> impl IntoElement {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .spacing(GAP)
        .child(
            label()
                .width(Size::px(LABEL_WIDTH))
                .color(color)
                .caption()
                .text(text.to_owned()),
        )
        .child(rect().width(Size::flex(1.)).child(field))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Every `.rs` file under `src`, with its path.
    fn sources(dir: &Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                found.push((path.display().to_string(), text));
            }
        }
    }

    #[test]
    fn screens_take_their_spacing_from_this_module() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let calls = [".spacing(", ".padding(", ".margin(", "wrap_spacing("];

        let literals: Vec<String> = files
            .iter()
            .flat_map(|(path, text)| {
                text.lines().enumerate().filter_map(move |(n, line)| {
                    let number = calls.iter().any(|call| {
                        line.split(call).skip(1).any(|rest| {
                            // Zero is no spacing at all, so it may stay.
                            let rest = rest.trim_start_matches(['(', ' ']);
                            rest.starts_with(|c: char| c.is_ascii_digit())
                                && !rest.starts_with("0.,")
                                && !rest.starts_with("0.)")
                        })
                    });
                    number.then(|| format!("{path}:{}: {}", n + 1, line.trim()))
                })
            })
            .collect();

        assert!(literals.is_empty(), "{}", literals.join("\n"));
    }
}
