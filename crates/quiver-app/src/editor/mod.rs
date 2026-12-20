//! Editor for one tab set. Keyed by set id, so switching sets drops the draft.

pub mod draft;

use freya::prelude::*;
use quiver_core::{BrowserKind, TabSet};

use crate::icons::{Icon, IconButton};
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, GAP_TIGHT, LABEL_WIDTH, PAGE_PADDING, field_row};
use crate::palette::{self, SWATCHES};
use crate::shortcuts::{self, Shortcut};
use draft::{Draft, DraftTab};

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
    on_delete: EventHandler<TabSet>,
    key: DiffKey,
}

impl Editor {
    /// `on_save` gets the edited set; `on_open` gets the set to launch, with
    /// its target already decided; `on_delete` gets the saved set once the
    /// user has confirmed.
    pub fn new(
        set: TabSet,
        on_save: impl Into<EventHandler<TabSet>>,
        on_open: impl Into<EventHandler<TabSet>>,
        on_delete: impl Into<EventHandler<TabSet>>,
    ) -> Self {
        Self {
            set,
            on_save: on_save.into(),
            on_open: on_open.into(),
            on_delete: on_delete.into(),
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
    #[cfg_attr(feature = "hotpath", hotpath::measure(label = "Editor::render"))]
    fn render(&self) -> impl IntoElement {
        let mut draft = use_state(|| Draft::from_set(&self.set));
        let name = use_state(|| self.set.name.clone());
        let profile = use_state(|| self.set.target.profile.clone().unwrap_or_default());
        let mut new_url = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let mut confirming = use_state(|| false);
        let mut menu_open = use_state(|| false);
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
        let mut save = {
            let edited = edited.clone();
            let on_save = self.on_save.clone();
            move || match edited() {
                Ok(set) => {
                    error.set(None);
                    on_save.call(set);
                }
                Err(e) => error.set(Some(e)),
            }
        };
        let on_save = {
            let mut save = save.clone();
            move |_: Event<PressEventData>| save()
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
        let on_toggle_menu = move |_: Event<PressEventData>| menu_open.toggle();
        let on_close_menu = move |_| menu_open.set(false);

        let on_delete = move |_: Event<PressEventData>| confirming.set(true);
        let on_keep = move |_: Event<PressEventData>| confirming.set(false);
        // Ctrl+S saves and Ctrl+O opens; Esc backs out of a delete. The
        // "Open in…" menu closes on Esc by itself.
        let on_shortcut = {
            let mut open_with = open_with.clone();
            move |e: Event<KeyboardEventData>| {
                if shortcuts::is_escape(&e) {
                    confirming.set_if_modified(false);
                    return;
                }
                match Shortcut::of(&e) {
                    Some(Shortcut::Save) => save(),
                    Some(Shortcut::Open) => open_with(None),
                    _ => {}
                }
            }
        };
        let on_confirm_delete = {
            let on_delete = self.on_delete.clone();
            let set = self.set.clone();
            move |_: Event<PressEventData>| {
                confirming.set(false);
                on_delete.call(set.clone());
            }
        };

        let colors = theme.read().colors.clone();
        // Only what the header shows; rows read the draft themselves.
        let (color, browser, tab_total) = {
            let current = draft.read();
            (
                current.color.clone(),
                current.browser.clone(),
                current.tabs.len(),
            )
        };

        let swatches = SWATCHES.iter().map(|(label, hex)| {
            let selected = color.as_deref() == Some(*hex);
            let on_pick = move |_: Event<PressEventData>| {
                let mut current = draft.write();
                current.color = (current.color.as_deref() != Some(*hex)).then(|| hex.to_string());
            };
            Chip::new()
                .key(*hex)
                .selected(selected)
                .on_press(on_pick)
                .child(palette::dot(Some(hex), colors.border))
                .child(*label)
        });

        let default_browsers = std::iter::once(("System default", None))
            .chain(
                BROWSERS
                    .iter()
                    .map(|(label, kind)| (*label, Some(kind.clone()))),
            )
            .map(|(label, kind)| {
                let selected = browser == kind;
                let on_pick = {
                    let kind = kind.clone();
                    move |_: Event<PressEventData>| draft.write().browser = kind.clone()
                };
                Chip::new()
                    .key(label)
                    .selected(selected)
                    .on_press(on_pick)
                    .child(label)
            });

        let open_in = BROWSERS.iter().map(|(label, kind)| {
            let on_open_in = {
                let mut open_with = open_with.clone();
                let kind = kind.clone();
                move |_: Event<PressEventData>| {
                    menu_open.set(false);
                    open_with(Some(kind.clone()));
                }
            };
            MenuButton::new()
                .key(*label)
                .on_press(on_open_in)
                .child(*label)
        });
        // The menu hangs from a zero-size anchor under its button, the way
        // Freya's Select places its list.
        let open_in_menu = rect()
            .child(
                Button::new()
                    .outline()
                    .on_press(on_toggle_menu)
                    .child("Open in…"),
            )
            .maybe_child(menu_open().then(|| {
                rect()
                    .width(Size::px(0.))
                    .height(Size::px(0.))
                    .child(Menu::new().on_close(on_close_menu).children(open_in))
            }));

        // While a delete waits for confirmation it takes the whole row, so
        // nothing else can be pressed by mistake.
        let actions = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(GAP);
        let actions = if *confirming.read() {
            actions
                .child(
                    label()
                        .width(Size::flex(1.))
                        .color(colors.error)
                        .text("Delete this set? It cannot be undone."),
                )
                .child(
                    Button::new()
                        .filled()
                        .on_press(on_confirm_delete)
                        .child("Confirm delete"),
                )
                .child(
                    TooltipContainer::new(Tooltip::new_text("Esc"))
                        .child(Button::new().outline().on_press(on_keep).child("Keep")),
                )
        } else {
            actions
                .child(
                    TooltipContainer::new(Tooltip::new_text(Shortcut::Open.hint()))
                        .child(Button::new().filled().on_press(on_open).child("Open")),
                )
                .child(open_in_menu)
                .child(
                    TooltipContainer::new(Tooltip::new_text(Shortcut::Save.hint()))
                        .child(Button::new().outline().on_press(on_save).child("Save")),
                )
                .child(rect().width(Size::flex(1.)))
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_delete)
                        .child(label().color(colors.error).text("Delete")),
                )
        };

        let header = rect()
            .width(Size::fill())
            .spacing(GAP_SECTION)
            .child(
                Input::new(name)
                    .placeholder("Name")
                    .width(Size::fill())
                    .on_pre_key_down(shortcuts::field_keys),
            )
            .child(actions)
            .maybe_child(
                error
                    .read()
                    .clone()
                    .map(|message| label().color(colors.error).text(message)),
            )
            .child(field_row(
                "Colour",
                colors.text_secondary,
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .spacing(GAP_SMALL)
                    .content(Content::wrap_spacing(GAP_SMALL))
                    .children(swatches),
            ))
            .child(field_row(
                "Browser",
                colors.text_secondary,
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .spacing(GAP_SMALL)
                    .content(Content::wrap_spacing(GAP_SMALL))
                    .children(default_browsers),
            ))
            .child(field_row(
                "Profile",
                colors.text_secondary,
                Input::new(profile)
                    .placeholder("Optional")
                    .width(Size::fill())
                    .on_pre_key_down(shortcuts::field_keys),
            ))
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(GAP)
                    .child(
                        label()
                            .width(Size::px(LABEL_WIDTH))
                            .color(colors.text_secondary)
                            .caption()
                            .text(format!("Tabs ({tab_total})")),
                    )
                    .child(
                        Input::new(new_url)
                            .placeholder("Add a URL")
                            .width(Size::flex(1.))
                            .on_pre_key_down(shortcuts::field_keys)
                            .on_submit(add_tab),
                    )
                    .child(Button::new().on_press(on_add_press).child("Add")),
            );

        // Only the rows on screen are built, so a captured window with
        // hundreds of tabs costs the same as one with ten.
        let tabs = VirtualScrollView::new_with_data(
            (draft, colors.text_secondary),
            |item, (draft, secondary)| {
                let draft = *draft;
                let rows = draft.read();
                let Some(tab) = rows.tabs.get(item.index) else {
                    return rect().into_element();
                };
                tab_row(draft, tab, item.index, rows.tabs.len(), *secondary)
            },
        )
        .length(tab_total)
        .item_size(ROW_HEIGHT)
        .width(Size::fill())
        .height(Size::flex(1.));

        rect()
            .expanded()
            .content(Content::Flex)
            .padding(PAGE_PADDING)
            .spacing(GAP_SECTION)
            .on_global_key_down(on_shortcut)
            .child(header)
            .child(tabs)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Height of one tab row; the virtual list needs it fixed.
const ROW_HEIGHT: f32 = 52.;

/// One tab: its title over its URL, both cut to one line, then the actions.
fn tab_row(
    mut draft: State<Draft>,
    tab: &DraftTab,
    index: usize,
    total: usize,
    secondary: Color,
) -> Element {
    let id = tab.id;
    let on_up = move |_: Event<PressEventData>| draft.write().move_tab(id, true);
    let on_down = move |_: Event<PressEventData>| draft.write().move_tab(id, false);
    let on_remove = move |_: Event<PressEventData>| draft.write().remove_tab(id);
    let url = tab.entry.url.to_string();
    let title = tab
        .entry
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .or_else(|| tab.entry.url.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.clone());

    rect()
        .key(id)
        .horizontal()
        .width(Size::fill())
        .height(Size::px(ROW_HEIGHT))
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .padding((0., GAP_SMALL))
        .spacing(GAP_SMALL)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(GAP_TIGHT)
                .child(
                    label()
                        .width(Size::fill())
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(title),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .caption()
                        .color(secondary)
                        .text(url),
                ),
        )
        .child(IconButton::new(Icon::Up, "Move up", on_up).enabled(index > 0))
        .child(IconButton::new(Icon::Down, "Move down", on_down).enabled(index + 1 < total))
        .child(IconButton::new(Icon::Remove, "Remove tab", on_remove))
        .into_element()
}
