//! Editor for one tab set. Keyed by set id, so switching sets drops the draft.

pub mod draft;

use freya::prelude::*;
use quiver_core::{BrowserKind, TabSet};

use crate::palette::{self, SWATCHES};
use draft::Draft;

/// Browsers offered as a default and in "Open in…".
const BROWSERS: [(&str, BrowserKind); 3] = [
    ("Brave", BrowserKind::Brave),
    ("Zen", BrowserKind::Zen),
    ("Firefox", BrowserKind::Firefox),
];

#[derive(PartialEq)]
pub struct Editor {
    set: TabSet,
    on_save: EventHandler<TabSet>,
    on_open: EventHandler<TabSet>,
    key: DiffKey,
}

impl Editor {
    /// `on_save` gets the edited set; `on_open` gets the set to launch, with
    /// its target already decided.
    pub fn new(
        set: TabSet,
        on_save: impl Into<EventHandler<TabSet>>,
        on_open: impl Into<EventHandler<TabSet>>,
    ) -> Self {
        Self {
            set,
            on_save: on_save.into(),
            on_open: on_open.into(),
            key: DiffKey::None,
        }
    }
}

impl KeyExt for Editor {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for Editor {
    fn render(&self) -> impl IntoElement {
        let mut draft = use_state(|| Draft::from_set(&self.set));
        let name = use_state(|| self.set.name.clone());
        let profile = use_state(|| self.set.target.profile.clone().unwrap_or_default());
        let mut new_url = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let theme = use_theme();

        // The draft with the text fields folded in, applied to the saved set.
        let edited = {
            let base = self.set.clone();
            move || {
                let mut current = draft.peek().clone();
                current.name = name.peek().clone();
                current.profile = profile.peek().clone();
                current.apply(&base)
            }
        };

        let mut add_tab = move |raw: String| {
            if raw.trim().is_empty() {
                return;
            }
            let added = draft.write().add_tab(&raw);
            match added {
                Ok(()) => {
                    new_url.set(String::new());
                    error.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
        };
        let on_add_press = move |_: Event<PressEventData>| {
            // Release the read guard before add_tab clears the field.
            let raw = new_url.peek().clone();
            add_tab(raw);
        };
        let on_save = {
            let edited = edited.clone();
            let on_save = self.on_save.clone();
            move |_: Event<PressEventData>| match edited() {
                Ok(set) => {
                    error.set(None);
                    on_save.call(set);
                }
                Err(e) => error.set(Some(e)),
            }
        };
        let open_with = {
            let on_open = self.on_open.clone();
            move |browser: Option<BrowserKind>| match edited() {
                Ok(mut set) => {
                    if let Some(browser) = browser {
                        // A profile belongs to the set's own browser.
                        set.target.browser = Some(browser);
                        set.target.profile = None;
                    }
                    error.set(None);
                    on_open.call(set);
                }
                Err(e) => error.set(Some(e)),
            }
        };
        let on_open = {
            let mut open_with = open_with.clone();
            move |_: Event<PressEventData>| open_with(None)
        };

        let colors = theme.read().colors.clone();
        let current = draft.read().clone();

        let swatches = SWATCHES.iter().map(|(label, hex)| {
            let selected = current.color.as_deref() == Some(*hex);
            let on_pick = move |_: Event<PressEventData>| {
                let mut current = draft.write();
                current.color = (current.color.as_deref() != Some(*hex)).then(|| hex.to_string());
            };
            let button = Button::new().key(*hex).compact().on_press(on_pick).child(
                rect()
                    .horizontal()
                    .center()
                    .spacing(6.)
                    .child(palette::dot(Some(hex), colors.border))
                    .child(*label),
            );
            if selected {
                button.filled()
            } else {
                button.outline()
            }
        });

        let default_browsers = std::iter::once(("System default", None))
            .chain(
                BROWSERS
                    .iter()
                    .map(|(label, kind)| (*label, Some(kind.clone()))),
            )
            .map(|(label, kind)| {
                let selected = current.browser == kind;
                let on_pick = {
                    let kind = kind.clone();
                    move |_: Event<PressEventData>| draft.write().browser = kind.clone()
                };
                let button = Button::new()
                    .key(label)
                    .compact()
                    .on_press(on_pick)
                    .child(label);
                if selected {
                    button.filled()
                } else {
                    button.outline()
                }
            });

        let open_in = BROWSERS.iter().map(|(label, kind)| {
            let on_open_in = {
                let mut open_with = open_with.clone();
                let kind = kind.clone();
                move |_: Event<PressEventData>| open_with(Some(kind.clone()))
            };
            Button::new()
                .key(*label)
                .compact()
                .outline()
                .on_press(on_open_in)
                .child(format!("Open in {label}"))
        });

        let last = current.tabs.len().saturating_sub(1);
        let tabs = current.tabs.iter().enumerate().map(|(index, tab)| {
            let id = tab.id;
            let on_up = move |_: Event<PressEventData>| draft.write().move_tab(id, true);
            let on_down = move |_: Event<PressEventData>| draft.write().move_tab(id, false);
            let on_remove = move |_: Event<PressEventData>| draft.write().remove_tab(id);
            rect()
                .key(id)
                .horizontal()
                .width(Size::fill())
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .spacing(6.)
                .child(
                    label()
                        .width(Size::flex(1.))
                        .max_lines(1)
                        .text(tab.entry.url.to_string()),
                )
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .enabled(index > 0)
                        .on_press(on_up)
                        .child("Up"),
                )
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .enabled(index < last)
                        .on_press(on_down)
                        .child("Down"),
                )
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_remove)
                        .child("Remove"),
                )
        });

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(16.)
                    .spacing(12.)
                    .child(Input::new(name).placeholder("Name").width(Size::fill()))
                    .child(
                        rect()
                            .horizontal()
                            .spacing(8.)
                            .child(Button::new().filled().on_press(on_save).child("Save"))
                            .child(Button::new().outline().on_press(on_open).child("Open"))
                            .children(open_in),
                    )
                    .maybe_child(
                        error
                            .read()
                            .clone()
                            .map(|message| label().color(colors.error).text(message)),
                    )
                    .child(section_title("Colour", colors.text_secondary))
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .spacing(6.)
                            .content(Content::wrap_spacing(6.))
                            .children(swatches),
                    )
                    .child(section_title("Default browser", colors.text_secondary))
                    .child(rect().horizontal().spacing(6.).children(default_browsers))
                    .child(
                        Input::new(profile)
                            .placeholder("Profile (optional)")
                            .width(Size::fill()),
                    )
                    .child(section_title(
                        format!("Tabs ({})", current.tabs.len()),
                        colors.text_secondary,
                    ))
                    .children(tabs)
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::Flex)
                            .spacing(8.)
                            .child(
                                Input::new(new_url)
                                    .placeholder("Add a URL")
                                    .width(Size::flex(1.))
                                    .on_submit(add_tab),
                            )
                            .child(Button::new().on_press(on_add_press).child("Add")),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn section_title(text: impl Into<String>, color: Color) -> impl IntoElement {
    label().color(color).caption().text(text.into())
}
