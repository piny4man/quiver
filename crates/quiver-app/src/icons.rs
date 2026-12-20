//! Icon buttons for row actions, the same in the editor and in Devices.

use freya::prelude::*;

/// The icons Quiver draws. Strokes use `currentColor`, so the button sets
/// their colour.
#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Up,
    Down,
    Remove,
    Rename,
}

impl Icon {
    fn svg(self) -> &'static [u8] {
        match self {
            Icon::Up => include_bytes!("../assets/icons/up.svg"),
            Icon::Down => include_bytes!("../assets/icons/down.svg"),
            Icon::Remove => include_bytes!("../assets/icons/remove.svg"),
            Icon::Rename => include_bytes!("../assets/icons/rename.svg"),
        }
    }
}

/// Side of the drawn icon.
const ICON_SIZE: f32 = 16.;

/// A flat button that shows only an icon. `name` is what screen readers
/// say. No tooltip: one per visible tab row costs a millisecond a scroll.
#[derive(PartialEq)]
pub struct IconButton {
    icon: Icon,
    name: &'static str,
    enabled: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl IconButton {
    pub fn new(
        icon: Icon,
        name: &'static str,
        on_press: impl Into<EventHandler<Event<PressEventData>>>,
    ) -> Self {
        Self {
            icon,
            name,
            enabled: true,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl KeyExt for IconButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for IconButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();

        // Freya only dims a disabled button a little; dim the icon itself
        // so an action that cannot run reads as such.
        let color = {
            let colors = &theme.read().colors;
            if self.enabled {
                colors.text_primary
            } else {
                colors.text_placeholder
            }
        };

        Button::new()
            .compact()
            .flat()
            .enabled(self.enabled)
            .on_press(self.on_press.clone())
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Image)
                    .a11y_alt(self.name)
                    .color(color)
                    .child(
                        SvgViewer::new(self.icon.svg())
                            .show_loader(false)
                            .width(Size::px(ICON_SIZE))
                            .height(Size::px(ICON_SIZE)),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
