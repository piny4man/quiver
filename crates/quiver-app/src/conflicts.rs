//! The Resolve pane: each set changed on this device and another without
//! either seeing the other, what differs, and how to settle it.

use freya::prelude::*;
use quiver_core::{Keep, SetConflicts};
use uuid::Uuid;

use crate::layout::{GAP, GAP_SMALL, PAGE_PADDING};
use crate::palette;

/// Lists every set with conflicts. Picking a choice calls `on_resolve`.
#[derive(PartialEq)]
pub struct ConflictsPane {
    entries: Vec<SetConflicts>,
    on_resolve: EventHandler<(Uuid, Keep)>,
}

impl ConflictsPane {
    pub fn new(entries: Vec<SetConflicts>, on_resolve: EventHandler<(Uuid, Keep)>) -> Self {
        Self {
            entries,
            on_resolve,
        }
    }
}

impl Component for ConflictsPane {
    fn render(&self) -> impl IntoElement {
        let rows = self.entries.iter().map(|entry| {
            ConflictRow::new(entry.clone(), self.on_resolve.clone()).key(entry.set.id)
        });

        rect()
            .expanded()
            .content(Content::Flex)
            .padding(PAGE_PADDING)
            .spacing(GAP)
            .child(label().title().text("Resolve conflicts"))
            .child(
                ScrollView::new()
                    .height(Size::flex(1.))
                    .spacing(GAP)
                    .children(rows),
            )
    }
}

/// One set: its name, what each device has, and the three choices.
#[derive(PartialEq)]
struct ConflictRow {
    entry: SetConflicts,
    on_resolve: EventHandler<(Uuid, Keep)>,
    key: DiffKey,
}

impl ConflictRow {
    fn new(entry: SetConflicts, on_resolve: EventHandler<(Uuid, Keep)>) -> Self {
        Self {
            entry,
            on_resolve,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for ConflictRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ConflictRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();

        let id = self.entry.set.id;

        let choose = |keep: Keep| {
            let on_resolve = self.on_resolve.clone();
            move |_: Event<PressEventData>| on_resolve.call((id, keep))
        };

        let colors = theme.read().colors.clone();
        let details = self.entry.conflicts.iter().map(|conflict| {
            label()
                .color(colors.text_secondary)
                .text(conflict.to_string())
                .into_element()
        });

        rect()
            .width(Size::fill())
            .padding(GAP)
            .spacing(GAP_SMALL)
            .corner_radius(8.)
            .background(colors.surface_primary)
            .child(
                rect()
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(GAP)
                    .child(palette::dot(self.entry.set.color.as_deref(), colors.border))
                    .child(label().max_lines(1).text(self.entry.set.name.clone())),
            )
            .children(details)
            .child(
                rect()
                    .horizontal()
                    .spacing(GAP)
                    .child(
                        Button::new()
                            .filled()
                            .on_press(choose(Keep::Mine))
                            .child("Keep mine"),
                    )
                    .child(
                        Button::new()
                            .outline()
                            .on_press(choose(Keep::Theirs))
                            .child("Keep theirs"),
                    )
                    .child(
                        Button::new()
                            .outline()
                            .on_press(choose(Keep::Both))
                            .child("Keep both"),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
