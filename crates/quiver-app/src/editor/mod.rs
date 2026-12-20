//! Editor for one tab set. Keyed by set id, so switching sets drops the draft.
//! Every change is saved as it is made; typing is saved after a pause.

pub mod draft;

use std::{cell::RefCell, rc::Rc, time::Duration};

use freya::prelude::*;
use quiver_core::{BrowserKind, TabSet};

use crate::browsers::{self, NO_BROWSER};
use crate::icons::{Icon, IconButton};
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, GAP_TIGHT, LABEL_WIDTH, PAGE_PADDING, field_row};
use crate::palette::{self, SWATCHES};
use crate::shortcuts::{self, Shortcut};
use draft::{Draft, DraftTab};

/// How long typing in the name or profile must pause before it is saved.
pub const SAVE_DELAY: Duration = Duration::from_millis(500);

/// What the editor says about the last change.
#[derive(Clone, PartialEq)]
enum SaveNote {
    /// Typing waits for a pause before it is saved.
    Saving,
    Saved,
    Failed(String),
}

/// Autosave bookkeeping kept outside reactive state: the pause timer and
/// the flush when the editor closes reach it, and the flush runs after the
/// editor's states may be gone.
struct Autosave {
    /// The edits last written, so a change back to them saves nothing.
    saved: Draft,
    /// The draft and set as of the last change, for the flush.
    latest: Draft,
    base: TabSet,
    /// Name and profile typed since, waiting for a pause.
    typed: Option<(String, String)>,
    /// Bumped by every change; a pause timer only saves if still current.
    generation: u64,
}

impl Autosave {
    fn new(set: &TabSet, draft: &Draft) -> Self {
        Self {
            saved: draft.clone(),
            latest: draft.clone(),
            base: set.clone(),
            typed: None,
            generation: 0,
        }
    }

    /// The set to write for typing still waiting for a pause, if any.
    fn take_typed(&mut self) -> Option<TabSet> {
        let (name, profile) = self.typed.take()?;
        let mut current = self.latest.clone();
        current.name = name;
        current.profile = profile;
        current.apply(&self.base).ok()
    }
}

/// Saves a set and says whether it worked.
pub type OnSave = Callback<TabSet, Result<(), String>>;

#[derive(PartialEq)]
pub struct Editor {
    set: TabSet,
    on_save: OnSave,
    on_open: EventHandler<TabSet>,
    on_delete: EventHandler<TabSet>,
    /// The supported browsers installed, offered as a default and in "Open in…".
    installed: Vec<BrowserKind>,
    key: DiffKey,
}

impl Editor {
    /// `on_save` gets the set after each change; `on_open` gets the set to launch, with
    /// its target already decided; `on_delete` gets the saved set once the
    /// user has confirmed.
    pub fn new(
        set: TabSet,
        on_save: impl Into<OnSave>,
        on_open: impl Into<EventHandler<TabSet>>,
        on_delete: impl Into<EventHandler<TabSet>>,
    ) -> Self {
        Self {
            set,
            on_save: on_save.into(),
            on_open: on_open.into(),
            on_delete: on_delete.into(),
            installed: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// The supported browsers installed on this machine. None by default.
    pub fn installed(mut self, installed: Vec<BrowserKind>) -> Self {
        self.installed = installed;
        self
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
        let base = use_reactive(&self.set);
        let mut draft = use_state(|| Draft::from_set(&self.set));
        let name = use_state(|| self.set.name.clone());
        let profile = use_state(|| self.set.target.profile.clone().unwrap_or_default());
        let mut new_url = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let mut note = use_state(|| None::<SaveNote>);
        let mut confirming = use_state(|| false);
        let mut menu_open = use_state(|| false);
        let autosave = use_hook(|| Rc::new(RefCell::new(Autosave::new(&self.set, &draft.peek()))));
        let theme = use_theme();

        // The draft with the text fields folded in.
        let current = move || {
            let mut current = draft.peek().clone();
            current.name = name.peek().clone();
            current.profile = profile.peek().clone();
            current
        };
        let edited = move || current().apply(&base.peek());

        let save_now = {
            let autosave = autosave.clone();
            let on_save = self.on_save.clone();
            move || {
                let current = current();
                let base = base.peek().clone();
                let unchanged = {
                    let mut state = autosave.borrow_mut();
                    state.generation += 1;
                    state.typed = None;
                    state.latest = current.clone();
                    state.base = base.clone();
                    state.saved == current
                };
                if unchanged {
                    // A change back to what is saved needs no save.
                    if note.peek().is_some() {
                        note.set_if_modified(Some(SaveNote::Saved));
                    }
                    error.set_if_modified(None);
                    return;
                }
                match current.apply(&base) {
                    Err(e) => {
                        error.set(Some(e));
                        note.set_if_modified(None);
                    }
                    Ok(set) => match on_save.call(set) {
                        Ok(()) => {
                            autosave.borrow_mut().saved = current;
                            error.set_if_modified(None);
                            note.set_if_modified(Some(SaveNote::Saved));
                        }
                        Err(e) => note.set(Some(SaveNote::Failed(e))),
                    },
                }
            }
        };
        // Other changes save at once. Their first run is at mount, before
        // any change.
        use_side_effect({
            let mut save_now = save_now.clone();
            let mut mounted = false;
            move || {
                let _ = draft.read();
                if std::mem::replace(&mut mounted, true) {
                    save_now();
                }
            }
        });
        // Typing is saved once it pauses for SAVE_DELAY. A key only notes
        // the text, so typing costs nothing with a long set open.
        use_side_effect({
            let autosave = autosave.clone();
            let save_now = save_now.clone();
            let mut mounted = false;
            move || {
                let typed = (name.read().clone(), profile.read().clone());
                if !std::mem::replace(&mut mounted, true) {
                    return;
                }
                let generation = {
                    let mut state = autosave.borrow_mut();
                    state.generation += 1;
                    state.typed = Some(typed);
                    state.generation
                };
                note.set_if_modified(Some(SaveNote::Saving));
                let autosave = autosave.clone();
                let mut save_now = save_now.clone();
                spawn(async move {
                    timer(SAVE_DELAY).await;
                    let current = autosave.borrow().generation == generation;
                    if current {
                        save_now();
                    }
                });
            }
        });
        // Leaving the set while typing still saves what was typed.
        use_drop({
            let autosave = autosave.clone();
            let on_save = self.on_save.clone();
            move || {
                let typed = autosave.borrow_mut().take_typed();
                if let Some(set) = typed {
                    let _ = on_save.call(set);
                }
            }
        });

        let mut add_tab = move |raw: String| {
            if raw.trim().is_empty() {
                return;
            }
            // A URL that does not parse leaves the draft untouched, so it
            // does not set off a save.
            if let Err(e) = draft::parse_url(&raw) {
                return error.set(Some(e));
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
        let on_retry = {
            let mut save_now = save_now.clone();
            move |_: Event<PressEventData>| save_now()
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
        // Ctrl+S saves without waiting for a pause and Ctrl+O opens; Esc
        // backs out of a delete. The "Open in…" menu closes on Esc by itself.
        let on_shortcut = {
            let mut open_with = open_with.clone();
            let mut save_now = save_now.clone();
            move |e: Event<KeyboardEventData>| {
                if shortcuts::is_escape(&e) {
                    confirming.set_if_modified(false);
                    return;
                }
                match Shortcut::of(&e) {
                    Some(Shortcut::Save) => save_now(),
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

        // A pinned browser that is not offered still shows, selected, so the
        // set says where it would open.
        let missing = browser
            .as_ref()
            .filter(|kind| !self.installed.contains(kind))
            .cloned();
        let default_browsers = std::iter::once(("System default".to_owned(), None))
            .chain(
                self.installed
                    .iter()
                    .map(|kind| (browsers::name(kind), Some(kind.clone()))),
            )
            .chain(missing.iter().map(|kind| {
                let why = match kind {
                    BrowserKind::Other(_) => "not supported",
                    _ => "not installed",
                };
                (
                    format!("{} ({why})", browsers::name(kind)),
                    Some(kind.clone()),
                )
            }))
            .map(|(label, kind)| {
                let selected = browser == kind;
                let on_pick = {
                    let kind = kind.clone();
                    move |_: Event<PressEventData>| draft.write().browser = kind.clone()
                };
                Chip::new()
                    .key(label.clone())
                    .selected(selected)
                    .on_press(on_pick)
                    .child(label)
            });
        let browser_note = if self.installed.is_empty() {
            Some(NO_BROWSER.to_owned())
        } else {
            missing.clone().map(|kind| match kind {
                BrowserKind::Other(other) => format!(
                    "Quiver does not support {other}, so this set opens in {}.",
                    browsers::name(&self.installed[0])
                ),
                kind => format!(
                    "{} is not installed, so this set cannot open. Pick another browser.",
                    browsers::name(&kind)
                ),
            })
        };

        let open_in = self.installed.iter().map(|kind| {
            let on_open_in = {
                let mut open_with = open_with.clone();
                let kind = kind.clone();
                move |_: Event<PressEventData>| {
                    menu_open.set(false);
                    open_with(Some(kind.clone()));
                }
            };
            MenuButton::new()
                .key(kind.to_string())
                .on_press(on_open_in)
                .child(browsers::name(kind))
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

        // The name and the set's actions share a row. While a delete waits
        // for confirmation it takes the whole row, so nothing else can be
        // pressed by mistake.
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
                    Input::new(name)
                        .placeholder("Name")
                        .width(Size::flex(1.))
                        .on_pre_key_down(shortcuts::field_keys),
                )
                .child(SaveStatus { note })
                .child(
                    TooltipContainer::new(Tooltip::new_text(Shortcut::Open.hint()))
                        .child(Button::new().filled().on_press(on_open).child("Open")),
                )
                // Nothing to pick from: the note under Browser says why.
                .maybe_child((!self.installed.is_empty()).then_some(open_in_menu))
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
            // The failure sits with the row it is about. Hidden, it takes no
            // room, so it cannot sit in the header's spaced list.
            .child(
                rect()
                    .width(Size::fill())
                    .child(actions)
                    .child(SaveFailure {
                        note,
                        on_retry: on_retry.into(),
                    }),
            )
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
            .maybe_child(browser_note.map(|note| {
                rect()
                    .width(Size::fill())
                    .padding((0., 0., 0., LABEL_WIDTH + GAP))
                    .child(label().width(Size::fill()).color(colors.error).text(note))
            }))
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

/// Fits "Saving…" in the caption font.
const SAVE_NOTE_WIDTH: f32 = 52.;

/// "Saving…" or "Saved" beside the name. Its own component, so a key that
/// starts a wait renders only this, not the editor.
#[derive(PartialEq)]
struct SaveStatus {
    note: State<Option<SaveNote>>,
}

impl Component for SaveStatus {
    fn render(&self) -> impl IntoElement {
        let text = match *self.note.read() {
            Some(SaveNote::Saving) => "Saving…",
            Some(SaveNote::Saved) => "Saved",
            _ => "",
        };
        let secondary = use_theme().read().colors.text_secondary;
        // A fixed width, so the note changing does not move the row.
        label()
            .width(Size::px(SAVE_NOTE_WIDTH))
            .text_align(TextAlign::End)
            .caption()
            .color(secondary)
            .text(text)
    }
}

/// Why the last change could not be saved, with a way to try again.
#[derive(PartialEq)]
struct SaveFailure {
    note: State<Option<SaveNote>>,
    on_retry: EventHandler<Event<PressEventData>>,
}

impl Component for SaveFailure {
    fn render(&self) -> impl IntoElement {
        let error = use_theme().read().colors.error;
        let Some(SaveNote::Failed(e)) = self.note.read().clone() else {
            return rect().into_element();
        };
        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .padding((GAP_SECTION, 0., 0., 0.))
            .spacing(GAP)
            .child(
                label()
                    .width(Size::flex(1.))
                    .color(error)
                    .text(format!("Could not save: {e}")),
            )
            .child(
                Button::new()
                    .outline()
                    .on_press(self.on_retry.clone())
                    .child("Retry"),
            )
            .into_element()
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
