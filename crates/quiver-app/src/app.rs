//! App root: the list of sets on the left, the editor (or the window
//! picker while capturing) on the right, with the result of the last action
//! above it.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::{Keep, TabSet};
use quiver_launch::{CAPTURE_BROWSERS, Window};
use uuid::Uuid;

use crate::backend::{Backend, CaptureError};
use crate::conflicts::ConflictsPane;
use crate::desktop;
use crate::editor::Editor;
use crate::icons::{self, Icon};
use crate::layout::{GAP, GAP_LARGE, GAP_SMALL, PAGE_PADDING, PANEL_PADDING};
use crate::palette;
use crate::settings::{Section, SectionKind, SettingsPage};
use crate::shortcuts::{self, Shortcut};
use crate::sync_indicator::SyncIndicator;
use crate::theme::quiver_theme;

/// One sidebar row: what the list shows of a set.
#[derive(Clone, PartialEq)]
struct SetSummary {
    id: Uuid,
    name: String,
    color: Option<String>,
    tabs: usize,
    /// Changed here and on another device; waits to be resolved.
    conflicted: bool,
}

/// What the right-hand side shows.
#[derive(Clone)]
enum Pane {
    Empty,
    /// Reading the browser windows to capture.
    Capturing,
    /// The windows to pick from while capturing.
    Picking(Vec<Window>),
    /// Capture found no browser it can read: the default browser, if any.
    NoBrowser(Option<String>),
    Set(Uuid),
    Settings(Section),
    /// The sets with conflicts and how to settle them.
    Conflicts,
}

/// Result of the last action, shown above the main pane until dismissed.
#[derive(Clone, PartialEq)]
enum Status {
    Info(String),
    Error(String),
}

pub struct QuiverApp {
    backend: Rc<dyn Backend>,
    sets: Vec<TabSet>,
}

impl QuiverApp {
    pub fn new(backend: Rc<dyn Backend>, sets: Vec<TabSet>) -> Self {
        Self { backend, sets }
    }
}

impl App for QuiverApp {
    #[cfg_attr(feature = "hotpath", hotpath::measure(label = "QuiverApp::render"))]
    fn render(&self) -> impl IntoElement {
        let theme = use_init_theme(quiver_theme);
        // Tasks started by a button outlive it: they belong to the app.
        let scope = current_scope_id();
        // The Sync screen reaches the backend through context.
        use_provide_context(|| self.backend.clone());
        let mut sets = use_state(|| self.sets.clone());
        // A store that cannot list them says so on the next reload.
        let mut conflicts = use_state(|| self.backend.conflicts().unwrap_or_default());
        let mut pane = use_state(|| Pane::Empty);
        // Looked up again whenever Settings → Browsers opens.
        let mut installed = use_state(|| self.backend.browsers());
        let mut status = use_state(|| None::<Status>);
        let mut filter = use_state(String::new);
        let search = use_a11y();
        // Reload the list when sync brings in sets from another device. An
        // open editor keeps its draft: it is keyed by set id.
        use_future({
            let backend = self.backend.clone();
            move || {
                let backend = backend.clone();
                let mut changes = backend.sync_changes();
                async move {
                    while changes.changed().await.is_ok() {
                        let fresh = backend.list().and_then(|fresh| {
                            backend.conflicts().map(|conflicted| (fresh, conflicted))
                        });
                        match fresh {
                            Ok((fresh, conflicted)) => {
                                sets.set(fresh);
                                conflicts.set(conflicted);
                            }
                            Err(e) => status.set(Some(Status::Error(format!(
                                "Could not reload the synced sets: {e}"
                            )))),
                        }
                    }
                }
            }
        });

        // What the sidebar shows, without cloning every set's tabs.
        let summaries = use_memo(move || {
            let conflicts = conflicts.read();
            sets.read()
                .iter()
                .map(|set| SetSummary {
                    id: set.id,
                    name: set.name.clone(),
                    color: set.color.clone(),
                    tabs: set.tabs.len(),
                    conflicted: conflicts.iter().any(|entry| entry.set.id == set.id),
                })
                .collect::<Vec<_>>()
        });
        // The rows the filter lets through: a name containing it, any case.
        let visible = use_memo(move || {
            let needle = filter.read().trim().to_lowercase();
            summaries
                .read()
                .iter()
                .filter(|set| set.name.to_lowercase().contains(&needle))
                .cloned()
                .collect::<Vec<_>>()
        });

        let create = {
            let backend = self.backend.clone();
            move || {
                let name = next_new_name(&sets.peek());
                match backend.create(&name, vec![]) {
                    Ok(set) => {
                        pane.set(Pane::Set(set.id));
                        sets.write().push(set);
                        status.set(None);
                    }
                    Err(e) => {
                        status.set(Some(Status::Error(format!("Could not create a set: {e}"))))
                    }
                }
            }
        };
        let on_new = {
            let mut create = create.clone();
            move |_: Event<PressEventData>| create()
        };
        // Saves a captured window as a new set named after it, and selects it.
        let save_window = {
            let backend = self.backend.clone();
            Rc::new(move |window: Window| {
                // Copies of the `State` handles keep this an `Fn`.
                let (mut pane, mut status, mut sets) = (pane, status, sets);
                let name = free_name(&sets.peek(), &window.title);
                match backend.create(&name, window.tabs) {
                    Ok(set) => {
                        status.set(Some(Status::Info(format!("Captured {}", set.name))));
                        pane.set(Pane::Set(set.id));
                        sets.write().push(set);
                    }
                    Err(e) => {
                        pane.set(Pane::Empty);
                        status.set(Some(Status::Error(format!("Could not save: {e}"))));
                    }
                }
            })
        };
        let on_capture = {
            let backend = self.backend.clone();
            let save_window = save_window.clone();
            move |_: Event<PressEventData>| {
                let capturing = backend.capture();
                status.set(None);
                pane.set(Pane::Capturing);
                let save_window = save_window.clone();
                let read = async move {
                    let windows = capturing.await;
                    // The user may have moved on while the windows were read.
                    if !matches!(*pane.peek(), Pane::Capturing) {
                        return;
                    }
                    match windows {
                        Ok(windows) if windows.is_empty() => {
                            pane.set(Pane::Empty);
                            status.set(Some(Status::Error(
                                "No open window has web pages to capture".into(),
                            )));
                        }
                        Ok(mut windows) if windows.len() == 1 => save_window(windows.remove(0)),
                        Ok(windows) => pane.set(Pane::Picking(windows)),
                        Err(CaptureError::Unsupported { browser }) => {
                            pane.set(Pane::NoBrowser(browser))
                        }
                        Err(e) => {
                            pane.set(Pane::Empty);
                            status.set(Some(Status::Error(format!("Could not capture: {e}"))));
                        }
                    }
                };
                spawn_in_scope(read, scope);
            }
        };
        let on_cancel_capture = move |_: Event<PressEventData>| pane.set(Pane::Empty);
        // Enter in the filter opens the first set it lets through.
        let on_search_submit = move |_: String| {
            let first = visible.peek().first().map(|set| set.id);
            if let Some(id) = first {
                pane.set(Pane::Set(id));
            }
        };
        // Ctrl+N and Ctrl+F; Esc empties the focused filter or stops picking
        // a window. The editor handles its own shortcuts.
        let on_shortcut = {
            let mut create = create.clone();
            move |e: Event<KeyboardEventData>| {
                if shortcuts::is_escape(&e) {
                    if search.is_focused() {
                        filter.set(String::new());
                    }
                    if matches!(
                        *pane.peek(),
                        Pane::Picking(_) | Pane::Settings(_) | Pane::Conflicts
                    ) {
                        pane.set(Pane::Empty);
                    }
                    return;
                }
                match Shortcut::of(&e) {
                    Some(Shortcut::NewSet) => create(),
                    Some(Shortcut::Search) => search.request_focus(),
                    _ => {}
                }
            }
        };
        // Opens Settings on a section, read afresh. A section that cannot
        // be read leaves the pane as it was and says why.
        let open_settings = {
            let backend = self.backend.clone();
            EventHandler::new(move |kind: SectionKind| {
                let section = match kind {
                    SectionKind::Sync => backend
                        .sync_state()
                        .map(|state| Section::Sync(Box::new(state)))
                        .map_err(|e| format!("Could not read sync settings: {e}")),
                    SectionKind::Browsers => backend
                        .launch_settings()
                        .map(Section::Browsers)
                        .map_err(|e| format!("Could not read the browser settings: {e}")),
                    SectionKind::About => Ok(Section::About),
                };
                match section {
                    Ok(section) => {
                        if kind == SectionKind::Browsers {
                            installed.set(backend.browsers());
                        }
                        status.set(None);
                        pane.set(Pane::Settings(section));
                    }
                    Err(e) => status.set(Some(Status::Error(e))),
                }
            })
        };
        // The editor saves every change itself and says how it went, so a
        // save leaves the status line alone.
        let on_save = {
            let backend = self.backend.clone();
            Callback::new(move |set: TabSet| {
                let saved = backend.save(&set)?;
                if let Some(slot) = sets.write().iter_mut().find(|s| s.id == saved.id) {
                    *slot = saved;
                }
                Ok(())
            })
        };
        let on_delete = {
            let backend = self.backend.clone();
            EventHandler::new(move |set: TabSet| match backend.delete(set.id) {
                Ok(()) => {
                    sets.write().retain(|s| s.id != set.id);
                    if matches!(*pane.peek(), Pane::Set(id) if id == set.id) {
                        pane.set(Pane::Empty);
                    }
                    status.set(Some(Status::Info(format!("Deleted {}", set.name))));
                }
                Err(e) => status.set(Some(Status::Error(format!(
                    "Could not delete {}: {e}",
                    set.name
                )))),
            })
        };
        // Settles a set, then reads the sets back: the choice can rename,
        // bring back or add one.
        let on_resolve = {
            let backend = self.backend.clone();
            EventHandler::new(move |(id, keep): (Uuid, Keep)| {
                let settled = backend.resolve(id, keep).and_then(|copy| {
                    let fresh = backend.list()?;
                    let conflicted = backend.conflicts()?;
                    Ok((copy, fresh, conflicted))
                });
                match settled {
                    Ok((copy, fresh, conflicted)) => {
                        let name = fresh
                            .iter()
                            .find(|set| set.id == id)
                            .map(|set| set.name.clone())
                            .unwrap_or_default();
                        let message = match copy {
                            Some(copy) => {
                                format!("Resolved {name} and saved their version as {}", copy.name)
                            }
                            None => format!("Resolved {name}"),
                        };
                        if conflicted.is_empty() {
                            pane.set(Pane::Empty);
                        }
                        sets.set(fresh);
                        conflicts.set(conflicted);
                        status.set(Some(Status::Info(message)));
                    }
                    Err(e) => status.set(Some(Status::Error(format!("Could not resolve: {e}")))),
                }
            })
        };
        let on_review = move |_: Event<PressEventData>| {
            status.set(None);
            pane.set(Pane::Conflicts);
        };
        let on_open = {
            let backend = self.backend.clone();
            EventHandler::new(move |set: TabSet| {
                let name = set.name.clone();
                let opening = backend.open(set);
                status.set(Some(Status::Info(format!("Opening {name}…"))));
                spawn(async move {
                    let message = match opening.await {
                        Ok(browser) => Status::Info(format!("Opened {name} in {browser}")),
                        Err(e) => Status::Error(format!("Could not open {name}: {e}")),
                    };
                    status.set(Some(message));
                });
            })
        };

        let colors = theme.read().colors.clone();
        let shown = pane.read().clone();
        let current = match shown {
            Pane::Set(id) => Some(id),
            _ => None,
        };

        let matches = visible.read().len();
        // Only the rows on screen are built, filtered or not.
        let set_list = VirtualScrollView::new_with_data(
            (
                visible,
                current,
                pane,
                (colors.text_inverse, colors.text_secondary, colors.border),
            ),
            |item, (visible, current, pane, colors)| {
                let visible = visible.read();
                let Some(set) = visible.get(item.index) else {
                    return rect().into_element();
                };
                set_row(set, *current == Some(set.id), *pane, *colors)
            },
        )
        .length(matches)
        .item_size(SET_ROW_HEIGHT + GAP_SMALL)
        .width(Size::fill())
        .height(Size::flex(1.));
        // The list, or what stands in for it, takes the free height so the
        // sync controls stay at the bottom.
        let set_list = if matches > 0 {
            set_list.into_element()
        } else {
            let no_match = (!sets.read().is_empty()).then(|| {
                label()
                    .width(Size::fill())
                    .text_align(TextAlign::Center)
                    .color(colors.text_secondary)
                    .text("No set matches")
            });
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .maybe_child(no_match)
                .into_element()
        };
        let capturing = matches!(shown, Pane::Capturing);
        let to_resolve = conflicts.read().len();
        let resolve_link = (to_resolve > 0).then(|| {
            let text = match to_resolve {
                1 => "1 set to resolve".to_owned(),
                n => format!("{n} sets to resolve"),
            };
            Button::new()
                .flat()
                .expanded()
                .on_press(on_review)
                .child(label().color(colors.warning).text(text))
        });
        let on_dismiss = move |_: Event<PressEventData>| status.set(None);
        let banner = status.read().clone().map(|status| {
            let (text, color) = match status {
                Status::Info(text) => (text, colors.text_secondary),
                Status::Error(text) => (text, colors.error),
            };
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .padding((GAP, GAP, GAP, PAGE_PADDING))
                .spacing(GAP)
                .background(colors.surface_primary)
                .child(label().width(Size::flex(1.)).color(color).text(text))
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_dismiss)
                        .child("Dismiss"),
                )
        });
        let editing = current.and_then(|id| sets.read().iter().find(|s| s.id == id).cloned());
        // Above the editor of a set with conflicts, until it is resolved.
        let conflicted =
            current.is_some_and(|id| conflicts.read().iter().any(|entry| entry.set.id == id));
        let notice = conflicted.then(|| {
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .padding((GAP, GAP, GAP, PAGE_PADDING))
                .spacing(GAP)
                .background(colors.surface_primary)
                .child(
                    label()
                        .width(Size::flex(1.))
                        .color(colors.warning)
                        .text(CHANGED_ELSEWHERE),
                )
                .child(
                    Button::new()
                        .compact()
                        .outline()
                        .on_press(on_review)
                        .child("Resolve"),
                )
        });
        let main = match (shown, editing) {
            (Pane::Picking(windows), _) => {
                let rows = windows.into_iter().enumerate().map(|(index, window)| {
                    let on_pick = {
                        let save_window = save_window.clone();
                        let window = window.clone();
                        move |_: Event<PressEventData>| save_window(window.clone())
                    };
                    let mut details = tab_count(window.tabs.len());
                    if window.focused {
                        details.push_str(" · focused");
                    }
                    Button::new()
                        .key(index)
                        .flat()
                        .expanded()
                        .on_press(on_pick)
                        .child(
                            rect()
                                .width(Size::fill())
                                .child(label().max_lines(1).text(window.title))
                                .child(
                                    label().caption().color(colors.text_secondary).text(details),
                                ),
                        )
                });
                rect()
                    .expanded()
                    .content(Content::Flex)
                    .padding(PAGE_PADDING)
                    .spacing(GAP)
                    .child(label().title().text("Pick a window to save as a set"))
                    .child(
                        ScrollView::new()
                            .height(Size::flex(1.))
                            .spacing(GAP_SMALL)
                            .children(rows),
                    )
                    .child(
                        Button::new()
                            .outline()
                            .on_press(on_cancel_capture)
                            .child("Cancel"),
                    )
                    .into_element()
            }
            (Pane::Capturing, _) => rect()
                .expanded()
                .center()
                .child(
                    label()
                        .color(colors.text_secondary)
                        .text("Reading the browser windows…"),
                )
                .into_element(),
            (Pane::Settings(section), _) => SettingsPage::new(
                section,
                installed.read().clone(),
                open_settings.clone(),
                EventHandler::new(move |()| pane.set(Pane::Empty)),
            )
            .into_element(),
            (Pane::Conflicts, _) => {
                ConflictsPane::new(conflicts.read().clone(), on_resolve).into_element()
            }
            (Pane::Set(_), Some(set)) => Editor::new(set.clone(), on_save, on_open, on_delete)
                .installed(installed.read().clone())
                .key(set.id)
                .into_element(),
            (Pane::NoBrowser(browser), _) => {
                let found = match browser {
                    Some(browser) => format!("Your default browser is {browser}"),
                    None => "No default browser found".into(),
                };
                rect()
                    .expanded()
                    .center()
                    .spacing(GAP)
                    .child(label().title().text(found))
                    .child(label().text(format!(
                        "Quiver can capture tabs from {}.",
                        and_list(&CAPTURE_BROWSERS)
                    )))
                    .child(
                        label()
                            .color(colors.text_secondary)
                            .text("Make one of them your default browser, then capture again."),
                    )
                    .into_element()
            }
            (Pane::Set(_) | Pane::Empty, _) if sets.read().is_empty() => {
                let start = |button: Button, text: &'static str, caption: &'static str| {
                    rect()
                        .width(Size::px(200.))
                        .cross_align(Alignment::Center)
                        .spacing(GAP_SMALL)
                        .child(button.child(text))
                        .child(
                            label()
                                .caption()
                                .text_align(TextAlign::Center)
                                .color(colors.text_secondary)
                                .text(caption),
                        )
                };
                rect()
                    .expanded()
                    .center()
                    .spacing(GAP_LARGE)
                    .child(
                        SvgViewer::new(desktop::SVG)
                            .width(Size::px(96.))
                            .height(Size::px(96.))
                            .a11y_alt("Quiver"),
                    )
                    .child(label().title().text("Welcome to Quiver"))
                    .child(label().color(colors.text_secondary).text(
                        "A set is a named list of tabs you open together in one browser window.",
                    ))
                    .child(
                        rect()
                            .horizontal()
                            .spacing(GAP_LARGE)
                            .child(start(
                                Button::new().filled().on_press(on_new.clone()),
                                "New set",
                                "Start empty and add links.",
                            ))
                            .child(start(
                                Button::new().outline().on_press(on_capture.clone()),
                                "Capture window",
                                "Save the tabs of an open browser window.",
                            )),
                    )
                    .into_element()
            }
            (Pane::Set(_) | Pane::Empty, _) => rect()
                .expanded()
                .center()
                .spacing(GAP_LARGE)
                .child(
                    SvgViewer::new(desktop::SVG)
                        .width(Size::px(96.))
                        .height(Size::px(96.))
                        .a11y_alt("Quiver"),
                )
                .child(
                    label()
                        .color(colors.text_secondary)
                        .text("Select a set or create one"),
                )
                .into_element(),
        };

        rect()
            .expanded()
            .horizontal()
            .content(Content::Flex)
            .on_global_key_down(on_shortcut)
            .theme_background()
            .theme_color()
            .child(
                rect()
                    .width(Size::px(260.))
                    .height(Size::fill())
                    .content(Content::Flex)
                    .padding(PANEL_PADDING)
                    .spacing(GAP)
                    .background(colors.surface_primary)
                    .child(
                        rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::Flex)
                            .spacing(GAP)
                            .child(
                                // At the window's left edge: a tooltip below
                                // would be centred and cut off.
                                TooltipContainer::new(Tooltip::new_text(NEW_SET_HINT))
                                    .position(AttachedPosition::Right)
                                    .child(
                                        Button::new()
                                            .filled()
                                            .height(Size::px(SIDEBAR_BUTTON_HEIGHT))
                                            .on_press(on_new)
                                            .child(
                                                icons::glyph(Icon::Plus, "New set")
                                                    .color(colors.text_inverse),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new()
                                    .outline()
                                    .width(Size::flex(1.))
                                    .height(Size::px(SIDEBAR_BUTTON_HEIGHT))
                                    .enabled(!capturing)
                                    .on_press(on_capture)
                                    .child(
                                        rect()
                                            .horizontal()
                                            .cross_align(Alignment::Center)
                                            .spacing(GAP)
                                            .child(
                                                icons::glyph(Icon::Capture, "Capture")
                                                    .color(colors.primary),
                                            )
                                            .child("Capture window"),
                                    ),
                            ),
                    )
                    .child(
                        Input::new(filter)
                            .a11y_id(search)
                            .placeholder(SEARCH_HINT)
                            .width(Size::fill())
                            .on_pre_key_down(shortcuts::field_keys)
                            .on_submit(on_search_submit),
                    )
                    .child(set_list)
                    .maybe_child(resolve_link)
                    .child(SyncIndicator::new(EventHandler::new({
                        let open_settings = open_settings.clone();
                        move |()| open_settings.call(SectionKind::Sync)
                    })))
                    .child(
                        Button::new()
                            .flat()
                            .expanded()
                            .on_press(move |_: Event<PressEventData>| {
                                open_settings.call(SectionKind::Sync)
                            })
                            .child("Settings"),
                    ),
            )
            .child(
                rect()
                    .width(Size::flex(1.))
                    .height(Size::fill())
                    .content(Content::Flex)
                    .maybe_child(banner)
                    .maybe_child(notice)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.))
                            .child(main),
                    ),
            )
    }
}

/// The sidebar's plus button says what it does on hover.
const NEW_SET_HINT: &str = "New set (Ctrl+N)";

/// Height of the New set and Capture window buttons, so the icon-only
/// one lines up with the one that has text.
const SIDEBAR_BUTTON_HEIGHT: f32 = 36.;

/// Above a set with conflicts: until resolved it shows this device's version.
const CHANGED_ELSEWHERE: &str =
    "Changed on another device too. Until you resolve it, this device's version shows.";

/// What the empty filter shows, with its shortcut.
const SEARCH_HINT: &str = "Search sets (Ctrl+F)";

/// Height of one set row, without the gap under it; the virtual list
/// needs it fixed.
const SET_ROW_HEIGHT: f32 = 56.;

/// One sidebar row: the set's colour, name and tab count. Pressing it
/// selects the set.
fn set_row(
    set: &SetSummary,
    is_selected: bool,
    mut pane: State<Pane>,
    (inverse, secondary, border): (Color, Color, Color),
) -> Element {
    let id = set.id;
    // The selected row sits on the accent; grey would not read there.
    let caption = if is_selected { inverse } else { secondary };
    let on_select = move |_: Event<PressEventData>| pane.set(Pane::Set(id));
    let mut details = tab_count(set.tabs);
    if set.conflicted {
        details.push_str(" · conflict");
    }
    let row = Button::new().expanded().on_press(on_select).child(
        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(GAP)
            .child(palette::dot(set.color.as_deref(), border))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .child(
                        label()
                            .width(Size::fill())
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(set.name.clone()),
                    )
                    .child(label().caption().color(caption).text(details)),
            ),
    );
    let row = if is_selected {
        row.filled()
    } else {
        row.flat()
    };
    rect()
        .key(id)
        .width(Size::fill())
        .height(Size::px(SET_ROW_HEIGHT + GAP_SMALL))
        .padding((0., 0., GAP_SMALL, 0.))
        .child(row)
        .into_element()
}

/// "New set", then "New set 2", "New set 3", … skipping names in use.
fn next_new_name(sets: &[TabSet]) -> String {
    free_name(sets, "New set")
}

/// `base`, then "`base` 2", "`base` 3", … skipping names in use.
fn free_name(sets: &[TabSet], base: &str) -> String {
    let base = base.trim();
    let taken = |name: &str| sets.iter().any(|s| s.name == name);
    std::iter::once(base.to_owned())
        .chain((2..).map(|n| format!("{base} {n}")))
        .find(|name| !taken(name))
        .expect("an unbounded sequence has a free name")
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn tab_count(count: usize) -> String {
    match count {
        1 => "1 tab".into(),
        n => format!("{n} tabs"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use freya_testing::prelude::*;
    use quiver_core::{
        BrowserKind, Conflict, DeviceId, Keep, LaunchSettings, LaunchTarget, SetConflicts,
        SyncSettings, TabEntry,
    };
    use quiver_launch::Window;
    use url::Url;

    use std::collections::HashMap;

    use quiver_sync::{PeerStatus, QueueStatus, SyncActivity};

    use super::*;
    use crate::backend::SyncState;
    use std::future::Future;
    use std::pin::Pin;

    use crate::backend::{
        CaptureError, CaptureFuture, Device, DeviceStatuses, KeyringToken, OpenFuture, PairFuture,
        RelayFuture,
    };

    struct FakeBackend {
        /// What `list` returns: the store after a sync.
        stored: RefCell<Vec<TabSet>>,
        changes: tokio::sync::watch::Sender<u64>,
        created: RefCell<Vec<TabSet>>,
        saved: RefCell<Vec<TabSet>>,
        opened: RefCell<Vec<TabSet>>,
        deleted: RefCell<Vec<Uuid>>,
        save_error: RefCell<Option<String>>,
        delete_error: Option<String>,
        windows: Result<Vec<Window>, CaptureError>,
        sync: RefCell<SyncState>,
        sync_error: Option<String>,
        /// Tokens written to the keyring, in order.
        tokens: RefCell<Vec<String>>,
        forgotten: Cell<usize>,
        tested: RefCell<Vec<(Url, Option<String>)>>,
        relay_result: Result<Duration, String>,
        /// The paired devices.
        devices: RefCell<Vec<Device>>,
        statuses: tokio::sync::watch::Sender<HashMap<String, PeerStatus>>,
        queue: tokio::sync::watch::Sender<Option<QueueStatus>>,
        activity: tokio::sync::watch::Sender<SyncActivity>,
        /// What `invite` resolves to.
        ticket: Result<String, String>,
        /// Tickets redeemed, in order.
        joined: RefCell<Vec<String>>,
        /// The device a redeemed ticket pairs with, or why it fails.
        join_result: Result<Device, String>,
        copied: RefCell<Vec<String>>,
        /// Web addresses and folders opened, in order.
        externals: RefCell<Vec<String>>,
        /// Why opening one fails, if it does.
        open_external_error: Option<String>,
        /// When set, tickets and pairings wait until the test calls `release`,
        /// like the real ones that wait on the network.
        hold: Cell<bool>,
        held: RefCell<Vec<tokio::sync::oneshot::Sender<()>>>,
        /// The supported browsers installed, in the order `browsers` gives.
        browsers: Vec<BrowserKind>,
        /// What `launch_settings` returns; `save_launch_settings` writes it.
        launch: RefCell<LaunchSettings>,
        launch_error: Option<String>,
        /// What `conflicts` returns; `resolve` takes a set out of it.
        conflicted: RefCell<Vec<SetConflicts>>,
        /// Sets settled, in order, with the choice made.
        resolved: RefCell<Vec<(Uuid, Keep)>>,
        /// What `list` returns once a set is settled: the store after it.
        after_resolve: RefCell<Option<Vec<TabSet>>>,
        /// The copy `Keep::Both` saves.
        copy: Option<TabSet>,
    }

    impl FakeBackend {
        /// Lets every held ticket and pairing finish.
        fn release(&self) {
            for gate in self.held.borrow_mut().drain(..) {
                let _ = gate.send(());
            }
        }

        /// Resolves to `result`, after `release` when holding.
        fn later<T: 'static>(&self, result: T) -> Pin<Box<dyn Future<Output = T>>> {
            if !self.hold.get() {
                return Box::pin(std::future::ready(result));
            }
            let (gate, opened) = tokio::sync::oneshot::channel();
            self.held.borrow_mut().push(gate);
            Box::pin(async move {
                let _ = opened.await;
                result
            })
        }
    }

    impl Default for FakeBackend {
        fn default() -> Self {
            Self {
                stored: RefCell::default(),
                changes: tokio::sync::watch::Sender::new(0),
                created: RefCell::default(),
                saved: RefCell::default(),
                opened: RefCell::default(),
                deleted: RefCell::default(),
                save_error: RefCell::default(),
                delete_error: None,
                windows: Ok(vec![]),
                sync: RefCell::new(SyncState {
                    settings: SyncSettings::default(),
                    token: KeyringToken::Missing,
                }),
                sync_error: None,
                tokens: RefCell::default(),
                forgotten: Cell::new(0),
                tested: RefCell::default(),
                relay_result: Ok(Duration::from_millis(120)),
                devices: RefCell::default(),
                statuses: tokio::sync::watch::Sender::new(HashMap::new()),
                queue: tokio::sync::watch::Sender::new(None),
                activity: tokio::sync::watch::Sender::new(SyncActivity::Off),
                ticket: Ok(TICKET.into()),
                joined: RefCell::default(),
                join_result: Ok(device("ffff0000", Some("Laptop"), PeerStatus::default())),
                copied: RefCell::default(),
                externals: RefCell::default(),
                open_external_error: None,
                hold: Cell::new(false),
                held: RefCell::default(),
                browsers: quiver_launch::SUPPORTED_BROWSERS.to_vec(),
                launch: RefCell::default(),
                launch_error: None,
                conflicted: RefCell::default(),
                resolved: RefCell::default(),
                after_resolve: RefCell::default(),
                copy: None,
            }
        }
    }

    impl Backend for FakeBackend {
        fn list(&self) -> Result<Vec<TabSet>, String> {
            Ok(self.stored.borrow().clone())
        }

        fn sync_changes(&self) -> tokio::sync::watch::Receiver<u64> {
            self.changes.subscribe()
        }

        fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String> {
            let created = TabSet {
                tabs,
                ..set(name, &[], LaunchTarget::default())
            };
            self.created.borrow_mut().push(created.clone());
            Ok(created)
        }

        fn capture(&self) -> CaptureFuture {
            self.later(self.windows.clone())
        }

        fn delete(&self, id: Uuid) -> Result<(), String> {
            if let Some(error) = &self.delete_error {
                return Err(error.clone());
            }
            self.deleted.borrow_mut().push(id);
            Ok(())
        }

        fn save(&self, set: &TabSet) -> Result<TabSet, String> {
            if let Some(error) = self.save_error.borrow().clone() {
                return Err(error);
            }
            self.saved.borrow_mut().push(set.clone());
            Ok(set.clone())
        }

        fn open(&self, set: TabSet) -> OpenFuture {
            let browser = set
                .target
                .browser
                .as_ref()
                .map_or("brave".to_owned(), ToString::to_string);
            self.opened.borrow_mut().push(set);
            Box::pin(std::future::ready(Ok(browser)))
        }

        fn conflicts(&self) -> Result<Vec<SetConflicts>, String> {
            Ok(self.conflicted.borrow().clone())
        }

        fn resolve(&self, id: Uuid, keep: Keep) -> Result<Option<TabSet>, String> {
            self.resolved.borrow_mut().push((id, keep));
            self.conflicted
                .borrow_mut()
                .retain(|entry| entry.set.id != id);
            if let Some(after) = self.after_resolve.borrow_mut().take() {
                *self.stored.borrow_mut() = after;
            }
            Ok(self.copy.clone().filter(|_| keep == Keep::Both))
        }

        fn sync_state(&self) -> Result<SyncState, String> {
            match &self.sync_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.sync.borrow().clone()),
            }
        }

        fn save_sync(&self, settings: &SyncSettings, token: Option<&str>) -> Result<(), String> {
            let mut sync = self.sync.borrow_mut();
            if let Some(token) = token {
                if let KeyringToken::Unavailable(why) = &sync.token {
                    return Err(format!("no system keyring: {why}"));
                }
                self.tokens.borrow_mut().push(token.to_owned());
                sync.token = KeyringToken::Saved;
            }
            sync.settings = settings.clone();
            Ok(())
        }

        fn forget_token(&self) -> Result<(), String> {
            self.forgotten.set(self.forgotten.get() + 1);
            self.sync.borrow_mut().token = KeyringToken::Missing;
            Ok(())
        }

        fn test_relay(&self, relay: Url, token: Option<String>) -> RelayFuture {
            self.tested.borrow_mut().push((relay, token));
            Box::pin(std::future::ready(self.relay_result.clone()))
        }

        fn devices(&self) -> Result<Vec<Device>, String> {
            Ok(self.devices.borrow().clone())
        }

        fn device_statuses(&self) -> DeviceStatuses {
            self.statuses.subscribe()
        }

        fn sync_activity(&self) -> tokio::sync::watch::Receiver<SyncActivity> {
            self.activity.subscribe()
        }

        fn queue_status(&self) -> tokio::sync::watch::Receiver<Option<QueueStatus>> {
            self.queue.subscribe()
        }

        fn invite(&self) -> PairFuture {
            self.later(self.ticket.clone())
        }

        fn join(&self, ticket: &str) -> PairFuture {
            self.joined.borrow_mut().push(ticket.to_owned());
            let result = self.join_result.clone().map(|device| {
                let name = device.name.clone().unwrap_or_default();
                self.devices.borrow_mut().push(device);
                name
            });
            self.later(result)
        }

        fn rename_device(&self, id: &str, name: Option<&str>) -> Result<(), String> {
            let mut devices = self.devices.borrow_mut();
            let device = devices.iter_mut().find(|d| d.id == id).ok_or("gone")?;
            device.name = name.map(str::to_owned);
            Ok(())
        }

        fn remove_device(&self, id: &str) -> Result<(), String> {
            self.devices.borrow_mut().retain(|d| d.id != id);
            Ok(())
        }

        fn copy(&self, text: String) -> Result<(), String> {
            self.copied.borrow_mut().push(text);
            Ok(())
        }

        fn data_dir(&self) -> std::path::PathBuf {
            DATA_DIR.into()
        }

        fn open_external(&self, target: &str) -> Result<(), String> {
            if let Some(e) = &self.open_external_error {
                return Err(e.clone());
            }
            self.externals.borrow_mut().push(target.to_owned());
            Ok(())
        }

        fn browsers(&self) -> Vec<BrowserKind> {
            self.browsers.clone()
        }

        fn launch_settings(&self) -> Result<LaunchSettings, String> {
            match &self.launch_error {
                Some(error) => Err(error.clone()),
                None => Ok(*self.launch.borrow()),
            }
        }

        fn save_launch_settings(&self, settings: &LaunchSettings) -> Result<(), String> {
            *self.launch.borrow_mut() = *settings;
            Ok(())
        }
    }

    const DATA_DIR: &str = "/home/me/.local/share/quiver";

    const TICKET: &str = "QUIVER-AEAQCAIBAEAQCAIB";

    fn device(id: &str, name: Option<&str>, status: PeerStatus) -> Device {
        Device {
            id: id.into(),
            name: name.map(str::to_owned),
            status,
        }
    }

    fn set(name: &str, urls: &[&str], target: LaunchTarget) -> TabSet {
        TabSet {
            id: uuid::Uuid::now_v7(),
            name: name.into(),
            color: None,
            tabs: urls
                .iter()
                .enumerate()
                .map(|(i, url)| TabEntry {
                    position: i as u32,
                    ..TabEntry::new(Url::parse(url).unwrap())
                })
                .collect(),
            target,
            updated_at: Default::default(),
            updated_by: DeviceId::new(),
            deleted: false,
        }
    }

    fn fixtures() -> Vec<TabSet> {
        vec![
            set("Reading", &["https://r.example/"], LaunchTarget::default()),
            set(
                "Work",
                &["https://a.example/", "https://b.example/"],
                LaunchTarget {
                    browser: Some(BrowserKind::Zen),
                    profile: Some("Work".into()),
                },
            ),
        ]
    }

    fn launch_with(backend: FakeBackend) -> (TestingRunner, Rc<FakeBackend>) {
        launch_sets(backend, fixtures())
    }

    fn launch_sets(backend: FakeBackend, sets: Vec<TabSet>) -> (TestingRunner, Rc<FakeBackend>) {
        let backend = Rc::new(backend);
        let app = QuiverApp::new(backend.clone(), sets);
        let render = move || app.render().into_element();
        let (mut runner, ()) = TestingRunner::new(render, (1000., 800.).into(), |_| {}, 1.0);
        runner.sync_and_update();
        (runner, backend)
    }

    fn launch() -> (TestingRunner, Rc<FakeBackend>) {
        launch_with(FakeBackend::default())
    }

    /// Text of every label and paragraph (inputs render paragraphs), in tree order.
    fn texts(runner: &TestingRunner) -> Vec<String> {
        runner.find_many(|_, element| {
            Label::try_downcast(element)
                .map(|label| label.text.to_string())
                .or_else(|| {
                    Paragraph::try_downcast(element)
                        .map(|p| p.spans.iter().map(|s| s.text.as_ref()).collect())
                })
        })
    }

    fn has_text(runner: &TestingRunner, text: &str) -> bool {
        texts(runner).iter().any(|t| t == text)
    }

    /// Clicks the centre of the `nth` label or paragraph showing `text`.
    fn click_nth(runner: &mut TestingRunner, text: &str, nth: usize) {
        let centers = runner.find_many(|node, element| {
            let shown = Label::try_downcast(element)
                .map(|label| label.text.to_string())
                .or_else(|| {
                    Paragraph::try_downcast(element)
                        .map(|p| p.spans.iter().map(|s| s.text.as_ref()).collect())
                })?;
            (shown == text).then(|| node.layout().area.center())
        });
        let center = *centers
            .get(nth)
            .unwrap_or_else(|| panic!("no #{nth} {text:?} in {:?}", texts(runner)));
        runner.click_cursor((center.x as f64, center.y as f64));
        runner.poll_n(Duration::from_millis(1), 3);
    }

    fn click(runner: &mut TestingRunner, text: &str) {
        click_nth(runner, text, 0);
    }

    /// Focuses the `nth` input showing `shown`, moves to its end, erases
    /// `erase` characters and types `text`.
    fn type_into(runner: &mut TestingRunner, shown: &str, nth: usize, erase: usize, text: &str) {
        click_nth(runner, shown, nth);
        runner.press_key(Key::Named(NamedKey::End));
        for _ in 0..erase {
            runner.press_key(Key::Named(NamedKey::Backspace));
        }
        runner.write_text(text);
        runner.poll_n(Duration::from_millis(1), 3);
    }

    /// Waits until a pause in typing has been saved.
    fn settle(runner: &mut TestingRunner) {
        runner.poll(Duration::from_millis(50), Duration::from_millis(800));
    }

    fn submit(runner: &mut TestingRunner) {
        runner.press_key(Key::Named(NamedKey::Enter));
        runner.poll_n(Duration::from_millis(1), 3);
    }

    fn last_saved(backend: &FakeBackend) -> TabSet {
        backend
            .saved
            .borrow()
            .last()
            .cloned()
            .expect("nothing saved")
    }

    /// The accessibility labels of the images on screen. An image is only
    /// there once its picture has loaded.
    fn image_labels(runner: &TestingRunner) -> Vec<String> {
        runner.find_many(|_, element| {
            let image = freya::elements::image::Image::try_downcast(element)?;
            image.accessibility.builder.label().map(str::to_owned)
        })
    }

    #[test]
    fn the_empty_pane_shows_the_logo() {
        let (runner, _) = launch();

        assert_eq!(image_labels(&runner), ["Quiver"]);
    }

    #[test]
    fn lists_sets_with_tab_counts() {
        let (runner, _) = launch();

        let shown = texts(&runner);

        for text in ["Reading", "1 tab", "Work", "2 tabs"] {
            assert!(shown.iter().any(|t| t == text), "{text:?} in {shown:?}");
        }
    }

    #[test]
    fn selecting_a_set_shows_its_editor() {
        let (mut runner, _) = launch();
        assert!(!has_text(&runner, "https://a.example/"));

        click(&mut runner, "Work");

        assert!(has_text(&runner, "https://a.example/"));
        assert!(has_text(&runner, "https://b.example/"));
    }

    #[test]
    fn saves_name_colour_browser_and_new_tab() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        // #0 is the sidebar row, #1 the name field, #2 the profile field.
        type_into(&mut runner, "Work", 1, 4, "Jobs");
        click(&mut runner, "Blue");
        click(&mut runner, "Firefox");
        type_into(&mut runner, "Add a URL", 0, 0, "c.example");
        submit(&mut runner);
        settle(&mut runner);

        let saved = last_saved(&backend);
        assert_eq!(saved.name, "Jobs");
        assert_eq!(saved.color.as_deref(), Some(crate::palette::SWATCHES[4].1));
        assert_eq!(saved.target.browser, Some(BrowserKind::Firefox));
        assert_eq!(saved.target.profile.as_deref(), Some("Work"));
        assert_eq!(saved.tabs.len(), 3);
        assert_eq!(saved.tabs[2].url.as_str(), "https://c.example/");
        assert!(has_text(&runner, "3 tabs"), "list follows the save");
    }

    #[test]
    fn a_change_saves_without_a_save_button() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        assert!(!has_text(&runner, "Save"));
        click(&mut runner, "Blue");

        let saved = last_saved(&backend);
        assert_eq!(saved.color.as_deref(), Some(crate::palette::SWATCHES[4].1));
        assert!(has_text(&runner, "Saved"));
    }

    #[test]
    fn opening_a_set_saves_nothing() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");
        settle(&mut runner);

        assert!(backend.saved.borrow().is_empty());
        assert!(!has_text(&runner, "Saved"));
    }

    #[test]
    fn typing_a_name_saves_once_after_a_pause() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        type_into(&mut runner, "Work", 1, 4, "Jobs");

        assert!(backend.saved.borrow().is_empty(), "not on every key");
        assert!(has_text(&runner, "Saving…"));
        settle(&mut runner);
        let names: Vec<_> = backend
            .saved
            .borrow()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert_eq!(names, ["Jobs"]);
        assert!(has_text(&runner, "Saved"));
    }

    #[test]
    fn leaving_a_set_saves_a_name_still_being_typed() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");
        type_into(&mut runner, "Work", 1, 4, "Jobs");

        click(&mut runner, "Reading");

        assert_eq!(last_saved(&backend).name, "Jobs");
    }

    #[test]
    fn an_empty_name_is_not_saved() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        type_into(&mut runner, "Work", 1, 4, "");
        settle(&mut runner);

        assert!(backend.saved.borrow().is_empty());
        assert!(has_text(&runner, "Name cannot be empty"));
    }

    #[test]
    fn the_name_shares_a_row_with_open_and_delete() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");

        // The name field shows "Work" right of the sidebar.
        let names: Vec<f64> = runner.find_many(|node, element| {
            let paragraph = Paragraph::try_downcast(element)?;
            let shown: String = paragraph.spans.iter().map(|s| s.text.as_ref()).collect();
            let area = node.layout().area;
            (shown == "Work" && area.min_x() > 260.).then(|| area.center().y as f64)
        });
        let name_y = names[0];
        let open = input_or_label(&runner, "Open").1;
        let delete = input_or_label(&runner, "Delete").1;
        assert!(
            (open - name_y).abs() < 4.,
            "Open at {open}, name at {name_y}"
        );
        assert!(
            (delete - name_y).abs() < 4.,
            "Delete at {delete}, name at {name_y}"
        );
        // Nothing hidden takes room between the name row and the colours.
        let colour = input_or_label(&runner, "Colour").1;
        assert!(
            colour - name_y < 50.,
            "Colour at {colour}, name at {name_y}"
        );
    }

    #[test]
    fn reorders_and_removes_tabs() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        click_icon(&mut runner, "Move down", 0);
        click_icon(&mut runner, "Remove tab", 1);

        let urls: Vec<_> = last_saved(&backend)
            .tabs
            .iter()
            .map(|t| t.url.to_string())
            .collect();
        assert_eq!(urls, ["https://b.example/"]);
    }

    #[test]
    fn adds_a_url_with_the_add_button() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        type_into(&mut runner, "Add a URL", 0, 0, "c.example");
        click(&mut runner, "Add");

        let saved = last_saved(&backend);
        assert_eq!(saved.tabs.len(), 3);
        assert_eq!(saved.tabs[2].url.as_str(), "https://c.example/");
    }

    #[test]
    fn rejects_an_invalid_url() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        type_into(&mut runner, "Add a URL", 0, 0, "http://");
        submit(&mut runner);

        assert!(
            texts(&runner).iter().any(|t| t.starts_with("invalid URL")),
            "{:?}",
            texts(&runner)
        );
        assert!(backend.saved.borrow().is_empty(), "nothing to save");
    }

    #[test]
    fn open_uses_the_set_target() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        click(&mut runner, "Open");

        let opened = backend.opened.borrow();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].target.browser, Some(BrowserKind::Zen));
        assert_eq!(opened[0].target.profile.as_deref(), Some("Work"));
        drop(opened);
        assert!(has_text(&runner, "Opened Work in zen"));
    }

    #[test]
    fn open_in_another_browser_drops_the_profile_and_does_not_save() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        assert!(
            !has_text(&runner, "Open in Brave"),
            "browsers wait in a menu"
        );
        click(&mut runner, "Open in…");
        // The menu sits above the browser chips, so it comes first.
        click_nth(&mut runner, "Brave", 0);

        let opened = backend.opened.borrow();
        assert_eq!(opened[0].target.browser, Some(BrowserKind::Brave));
        assert_eq!(opened[0].target.profile, None);
        assert!(backend.saved.borrow().is_empty());
    }

    fn with_browsers(browsers: &[BrowserKind]) -> FakeBackend {
        FakeBackend {
            browsers: browsers.to_vec(),
            ..FakeBackend::default()
        }
    }

    #[test]
    fn the_editor_offers_only_installed_browsers() {
        let (mut runner, backend) =
            launch_with(with_browsers(&[BrowserKind::Zen, BrowserKind::Brave]));
        click(&mut runner, "Work");

        assert!(has_text(&runner, "Zen"));
        assert!(has_text(&runner, "Brave"));
        assert!(!has_text(&runner, "Firefox"), "{:?}", texts(&runner));

        click(&mut runner, "Open in…");
        // The menu sits above the browser chips: one more of each, none of Firefox.
        assert!(!has_text(&runner, "Firefox"));
        click_nth(&mut runner, "Brave", 0);
        assert_eq!(
            backend.opened.borrow()[0].target.browser,
            Some(BrowserKind::Brave)
        );
    }

    #[test]
    fn a_set_pinned_to_a_browser_that_is_not_installed_says_so() {
        // Work is pinned to Zen.
        let (mut runner, _) = launch_with(with_browsers(&[BrowserKind::Brave]));
        click(&mut runner, "Work");

        assert!(has_text(&runner, "Zen (not installed)"));
        assert!(has_text(
            &runner,
            "Zen is not installed, so this set cannot open. Pick another browser."
        ));
        assert_eq!(
            look_of(&runner, "Zen (not installed)").0,
            Some(crate::theme::ACCENT)
        );

        click(&mut runner, "Brave");

        assert!(!has_text(&runner, "Zen (not installed)"));
        assert!(!has_text(
            &runner,
            "Zen is not installed, so this set cannot open. Pick another browser."
        ));
    }

    #[test]
    fn with_no_supported_browser_the_editor_says_so() {
        let (mut runner, _) = launch_with(with_browsers(&[]));
        click(&mut runner, "Reading");

        assert!(has_text(&runner, NO_BROWSER));
        assert!(has_text(&runner, "System default"));
    }

    const NO_BROWSER: &str =
        "No supported browser is installed. Install Zen, Firefox or Brave to open sets.";

    #[test]
    fn the_browsers_pane_lists_which_supported_browsers_are_installed() {
        let (mut runner, _) = launch_with(with_browsers(&[BrowserKind::Zen, BrowserKind::Brave]));

        open_settings(&mut runner, "Browsers");

        let shown = texts(&runner);
        let pos = |text: &str| {
            shown
                .iter()
                .position(|t| t == text)
                .unwrap_or_else(|| panic!("{text:?} in {shown:?}"))
        };
        assert!(pos("Zen") < pos("Firefox") && pos("Firefox") < pos("Brave"));
        assert_eq!(
            shown.iter().filter(|t| *t == "Installed").count(),
            2,
            "{shown:?}"
        );
        assert_eq!(shown.iter().filter(|t| *t == "Not installed").count(), 1);
        assert!(!has_text(&runner, NO_BROWSER));
    }

    #[test]
    fn the_browsers_pane_says_when_none_is_installed() {
        let (mut runner, _) = launch_with(with_browsers(&[]));

        open_settings(&mut runner, "Browsers");

        assert!(has_text(&runner, NO_BROWSER));
    }

    #[test]
    fn the_xdg_open_switch_is_off_and_saves_when_turned_on() {
        let (mut runner, backend) = launch();
        open_settings(&mut runner, "Browsers");
        let (on, at) = the_switch(&runner);
        assert!(!on);

        runner.click_cursor(at);
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(the_switch(&runner).0);
        assert_eq!(
            *backend.launch.borrow(),
            LaunchSettings {
                xdg_open_fallback: true
            }
        );
    }

    #[test]
    fn the_xdg_open_switch_shows_the_saved_setting() {
        let backend = FakeBackend::default();
        backend.launch.borrow_mut().xdg_open_fallback = true;
        let (mut runner, _) = launch_with(backend);

        open_settings(&mut runner, "Browsers");

        assert!(the_switch(&runner).0);
    }

    #[test]
    fn the_browsers_pane_reports_unreadable_settings() {
        let (mut runner, _) = launch_with(FakeBackend {
            launch_error: Some("database is locked".into()),
            ..FakeBackend::default()
        });

        open_settings(&mut runner, "Browsers");

        assert!(has_text(
            &runner,
            "Could not read the browser settings: database is locked"
        ));
    }

    #[test]
    fn esc_closes_the_browsers_pane() {
        let (mut runner, _) = launch();
        open_settings(&mut runner, "Browsers");
        assert!(has_text(&runner, "Not installed") || has_text(&runner, "Installed"));

        runner.press_key(Key::Named(NamedKey::Escape));
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(!has_text(&runner, "Installed"));
    }

    /// Background and text colour of the element whose own label shows
    /// `text`, such as a button or a chip.
    fn look_of(runner: &TestingRunner, text: &str) -> (Option<Color>, Option<Color>) {
        let found = runner.find(|node, element| {
            let rect = Rect::try_downcast(element)?;
            let shows = node.children().iter().any(|child| {
                Label::try_downcast(child.element().as_ref()).is_some_and(|l| l.text == text)
            });
            let solid = |fill: &Fill| match fill {
                Fill::Color(color) => Some(*color),
                _ => None,
            };
            shows.then(|| {
                (
                    solid(&rect.style.background),
                    rect.text_style_data.color.as_ref().and_then(solid),
                )
            })
        });
        found.unwrap_or_else(|| panic!("nothing shows {text:?}"))
    }

    /// Centre and colour of each icon button whose accessible name is `alt`.
    fn icons(runner: &TestingRunner, alt: &str) -> Vec<((f64, f64), Color)> {
        runner.find_many(|node, element| {
            let rect = Rect::try_downcast(element)?;
            (rect.accessibility.builder.label() == Some(alt)).then(|| {
                let center = node.layout().area.center();
                let color = match rect.text_style_data.color {
                    Some(Fill::Color(color)) => color,
                    _ => panic!("{alt:?} has no colour"),
                };
                ((center.x as f64, center.y as f64), color)
            })
        })
    }

    fn click_icon(runner: &mut TestingRunner, alt: &str, nth: usize) {
        let center = icons(runner, alt)
            .get(nth)
            .unwrap_or_else(|| panic!("no #{nth} {alt:?} icon"))
            .0;
        runner.click_cursor(center);
        runner.poll_n(Duration::from_millis(1), 3);
    }

    /// Moves the pointer off every control, so nothing shows its hover look.
    fn hover_nothing(runner: &mut TestingRunner) {
        runner.move_cursor((999., 799.));
        runner.poll_n(Duration::from_millis(1), 3);
    }

    #[test]
    fn open_is_the_main_action() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");
        hover_nothing(&mut runner);

        assert_eq!(look_of(&runner, "Open").0, Some(crate::theme::ACCENT));
        assert!(has_text(&runner, "Open in…"));
    }

    #[test]
    fn colour_and_browser_options_are_chips() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");
        hover_nothing(&mut runner);

        // Selected: filled with the accent. Not selected: plain text, not
        // accent text that reads as a link.
        assert_eq!(look_of(&runner, "Zen").0, Some(crate::theme::ACCENT));
        for option in ["Firefox", "Blue"] {
            let (background, text) = look_of(&runner, option);
            assert_ne!(background, Some(crate::theme::ACCENT), "{option}");
            assert_ne!(
                text,
                Some(crate::theme::ACCENT),
                "{option} looks like a link"
            );
        }

        click(&mut runner, "Firefox");
        hover_nothing(&mut runner);

        assert_eq!(look_of(&runner, "Firefox").0, Some(crate::theme::ACCENT));
        assert_ne!(look_of(&runner, "Zen").0, Some(crate::theme::ACCENT));
        assert_eq!(
            last_saved(&backend).target.browser,
            Some(BrowserKind::Firefox)
        );
    }

    #[test]
    fn the_profile_field_has_a_label() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");

        assert!(has_text(&runner, "Profile"));
    }

    #[test]
    fn tab_actions_are_icon_buttons_and_dim_when_disabled() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");

        let up = icons(&runner, "Move up");
        let down = icons(&runner, "Move down");
        assert_eq!((up.len(), down.len()), (2, 2), "one of each per tab");
        assert_eq!(icons(&runner, "Remove tab").len(), 2);
        assert!(!has_text(&runner, "Up"), "no text buttons");

        // The first tab cannot move up, the last cannot move down.
        let (dim, lit) = (up[0].1, up[1].1);
        assert!(
            u16::from(dim.r()) * 2 < u16::from(lit.r()),
            "disabled {dim:?} vs enabled {lit:?}"
        );
        assert_eq!(down[1].1, dim);
        assert_eq!(down[0].1, lit);
    }

    #[test]
    fn device_actions_are_the_same_icon_buttons_as_the_editor() {
        let (runner, _) = launch_sync(with_devices(vec![device(
            "aaaa1111",
            Some("Laptop"),
            PeerStatus::default(),
        )]));

        let rename = icons(&runner, "Rename device");
        let remove = icons(&runner, "Remove device");
        assert_eq!((rename.len(), remove.len()), (1, 1));
        assert!(!has_text(&runner, "Rename"));
        assert_eq!(rename[0].1, remove[0].1, "one icon colour");
    }

    #[test]
    fn new_set_is_created_and_selected() {
        let (mut runner, backend) = launch();

        click_icon(&mut runner, "New set", 0);

        let created: Vec<_> = backend
            .created
            .borrow()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert_eq!(created, ["New set"]);
        assert!(has_text(&runner, "0 tabs"));
        assert!(has_text(&runner, "Add a URL"), "editor is open");
    }

    #[test]
    fn a_failed_save_keeps_the_change_until_a_retry_saves_it() {
        let (mut runner, backend) = launch_with(FakeBackend {
            save_error: RefCell::new(Some("disk full".into())),
            ..FakeBackend::default()
        });
        click(&mut runner, "Work");

        click(&mut runner, "Blue");

        assert!(has_text(&runner, "Could not save: disk full"));
        assert!(!has_text(&runner, "Saved"));
        backend.save_error.replace(None);
        click(&mut runner, "Retry");

        let saved = last_saved(&backend);
        assert_eq!(saved.color.as_deref(), Some(crate::palette::SWATCHES[4].1));
        assert!(!has_text(&runner, "Could not save: disk full"));
        assert!(has_text(&runner, "Saved"));
    }

    fn window(title: &str, urls: &[&str], focused: bool) -> Window {
        Window {
            title: title.into(),
            focused,
            tabs: urls
                .iter()
                .map(|url| TabEntry {
                    title: Some(format!("{url} title")),
                    ..TabEntry::new(Url::parse(url).unwrap())
                })
                .collect(),
        }
    }

    fn launch_capturing(
        windows: Result<Vec<Window>, CaptureError>,
    ) -> (TestingRunner, Rc<FakeBackend>) {
        launch_with(FakeBackend {
            windows,
            ..FakeBackend::default()
        })
    }

    #[test]
    fn capture_lists_the_open_windows_and_saves_the_picked_one() {
        let (mut runner, backend) = launch_capturing(Ok(vec![
            window("Docs", &["https://d.example/"], false),
            window("News", &["https://n.example/", "https://m.example/"], true),
        ]));

        click(&mut runner, "Capture window");

        assert!(has_text(&runner, "Docs"));
        assert!(has_text(&runner, "News"));
        assert!(
            has_text(&runner, "2 tabs · focused"),
            "{:?}",
            texts(&runner)
        );
        assert!(
            backend.created.borrow().is_empty(),
            "nothing saved before a pick"
        );

        click(&mut runner, "News");

        let created = backend
            .created
            .borrow()
            .last()
            .cloned()
            .expect("nothing created");
        assert_eq!(created.name, "News");
        let urls: Vec<_> = created.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, ["https://n.example/", "https://m.example/"]);
        assert_eq!(
            created.tabs[0].title.as_deref(),
            Some("https://n.example/ title")
        );
        assert!(
            has_text(&runner, "https://m.example/"),
            "editor shows the new set"
        );
        assert!(has_text(&runner, "Captured News"));
    }

    #[test]
    fn a_single_window_is_captured_without_asking() {
        let (mut runner, backend) =
            launch_capturing(Ok(vec![window("Docs", &["https://d.example/"], true)]));

        click(&mut runner, "Capture window");

        let created = backend.created.borrow();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].name, "Docs");
        drop(created);
        assert!(has_text(&runner, "https://d.example/"));
    }

    #[test]
    fn a_captured_name_already_in_use_gets_a_number() {
        let (mut runner, backend) =
            launch_capturing(Ok(vec![window("Work", &["https://w.example/"], true)]));

        click(&mut runner, "Capture window");

        assert_eq!(backend.created.borrow()[0].name, "Work 2");
    }

    #[test]
    fn a_first_run_welcomes_and_explains_sets() {
        let (runner, _) = launch_sets(FakeBackend::default(), vec![]);

        let (x, _) = center_of(&runner, "Welcome to Quiver");
        assert!(x > 260., "shown in the main pane, at x = {x}");
        assert!(has_text(
            &runner,
            "A set is a named list of tabs you open together in one browser window."
        ));
        assert!(!has_text(&runner, "Select a set or create one"));
    }

    #[test]
    fn with_sets_and_none_selected_the_short_empty_pane_shows() {
        let (runner, _) = launch();

        assert!(has_text(&runner, "Select a set or create one"));
        assert!(!has_text(&runner, "Welcome to Quiver"));
    }

    #[test]
    fn the_welcome_starts_a_new_set() {
        let (mut runner, backend) = launch_sets(FakeBackend::default(), vec![]);

        // The sidebar's New set is a plus; the only text is the welcome's.
        click(&mut runner, "New set");

        assert_eq!(backend.created.borrow().len(), 1);
        assert!(!has_text(&runner, "Welcome to Quiver"));
    }

    #[test]
    fn the_welcome_starts_a_capture() {
        let backend = FakeBackend {
            windows: Ok(vec![window("Docs", &["https://d.example/"], true)]),
            ..FakeBackend::default()
        };
        let (mut runner, backend) = launch_sets(backend, vec![]);

        click_nth(&mut runner, "Capture window", 1);

        let created = backend.created.borrow();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].name, "Docs");
    }

    #[test]
    fn capture_without_a_supported_browser_names_the_supported_ones() {
        let (mut runner, backend) = launch_capturing(Err(CaptureError::Unsupported {
            browser: Some("vivaldi".into()),
        }));
        click(&mut runner, "Capture window");

        let supported = "Quiver can capture tabs from Firefox, Zen and Brave.";
        let (x, _) = center_of(&runner, supported);
        assert!(x > 260., "shown in the main pane, at x = {x}");
        assert!(has_text(&runner, "Your default browser is vivaldi"));
        assert!(has_text(
            &runner,
            "Make one of them your default browser, then capture again."
        ));
        assert!(backend.created.borrow().is_empty());
    }

    #[test]
    fn capture_without_a_default_browser_says_none_was_found() {
        let (mut runner, _) = launch_capturing(Err(CaptureError::Unsupported { browser: None }));
        click(&mut runner, "Capture window");

        assert!(has_text(&runner, "No default browser found"));
        assert!(has_text(
            &runner,
            "Quiver can capture tabs from Firefox, Zen and Brave."
        ));
    }

    #[test]
    fn capture_can_be_cancelled() {
        let (mut runner, backend) = launch_capturing(Ok(vec![
            window("Docs", &["https://d.example/"], false),
            window("News", &["https://n.example/"], true),
        ]));
        click(&mut runner, "Capture window");

        click(&mut runner, "Cancel");

        assert!(!has_text(&runner, "Docs"));
        assert!(has_text(&runner, "Select a set or create one"));
        assert!(backend.created.borrow().is_empty());
    }

    #[test]
    fn capture_errors_and_empty_sessions_are_shown() {
        let (mut runner, _) = launch_capturing(Err(CaptureError::Failed(
            "no session file found for brave".into(),
        )));
        click(&mut runner, "Capture window");
        assert!(has_text(
            &runner,
            "Could not capture: no session file found for brave"
        ));

        let (mut runner, backend) = launch_capturing(Ok(vec![]));
        click(&mut runner, "Capture window");
        assert!(has_text(&runner, "No open window has web pages to capture"));
        assert!(backend.created.borrow().is_empty());
    }

    /// How the label showing `text` truncates, for each label showing it.
    fn overflow_of(runner: &TestingRunner, text: &str) -> Vec<Option<TextOverflow>> {
        runner.find_many(|_, element| {
            let label = Label::try_downcast(element)?;
            (label.text.as_ref() == text).then(|| label.text_style_data.text_overflow.clone())
        })
    }

    #[test]
    fn a_long_set_mounts_only_the_visible_tab_rows() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), vec![long_set("Long", 500)]);

        click(&mut runner, "Long");

        let rows = icons(&runner, "Remove tab").len();
        assert!(rows > 0, "some rows are shown");
        assert!(rows < 40, "{rows} of 500 rows mounted");
        assert!(has_text(&runner, "Tabs (500)"));
    }

    #[test]
    fn tab_rows_show_the_title_and_the_url() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), vec![long_set("Long", 3)]);

        click(&mut runner, "Long");

        let url = "https://site1.example/articles/1?ref=quiver";
        assert!(has_text(&runner, "Page 1 of a long research session"));
        assert!(has_text(&runner, url));
        assert_eq!(overflow_of(&runner, url), [Some(TextOverflow::Ellipsis)]);
        assert_eq!(
            overflow_of(&runner, "Page 1 of a long research session"),
            [Some(TextOverflow::Ellipsis)]
        );
    }

    #[test]
    fn an_untitled_tab_shows_its_host_as_the_title() {
        let (mut runner, _) = launch();

        click(&mut runner, "Work");

        assert!(has_text(&runner, "a.example"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "https://a.example/"));
    }

    #[test]
    fn long_set_names_are_cut_with_an_ellipsis() {
        let (runner, _) = launch();

        assert_eq!(overflow_of(&runner, "Work"), [Some(TextOverflow::Ellipsis)]);
    }

    /// Sync stores `sets` as if another device sent them, and tells the app.
    fn sync_brings(runner: &mut TestingRunner, backend: &FakeBackend, sets: Vec<TabSet>) {
        // Let the app settle first, as it has by the time a peer syncs.
        runner.poll_n(Duration::from_millis(1), 3);
        *backend.stored.borrow_mut() = sets;
        backend.changes.send_modify(|count| *count += 1);
        runner.poll_n(Duration::from_millis(1), 3);
    }

    #[test]
    fn sets_from_another_device_show_up() {
        let sets = fixtures();
        let (mut runner, backend) = launch_sets(FakeBackend::default(), sets.clone());
        let mut sets = sets;
        sets.push(set(
            "From laptop",
            &["https://example.com/"],
            LaunchTarget::default(),
        ));

        sync_brings(&mut runner, &backend, sets);

        assert!(has_text(&runner, "From laptop"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "Work"), "the other sets stay");
    }

    #[test]
    fn a_synced_change_leaves_the_open_draft_alone() {
        let sets = fixtures();
        let (mut runner, backend) = launch_sets(FakeBackend::default(), sets.clone());
        click(&mut runner, "Work");
        type_into(&mut runner, "Work", 1, 4, "Job");
        let mut sets = sets;
        sets[1].tabs.clear();

        sync_brings(&mut runner, &backend, sets);
        settle(&mut runner);

        let saved = last_saved(&backend);
        assert_eq!(saved.name, "Job", "the typed name is kept");
    }

    /// Work, renamed to Job on another device while this one kept Work.
    fn renamed_apart(sets: &[TabSet]) -> SetConflicts {
        SetConflicts {
            set: sets[1].clone(),
            conflicts: vec![Conflict::Name {
                mine: "Work".into(),
                theirs: "Job".into(),
            }],
        }
    }

    fn with_conflicts(conflicts: Vec<SetConflicts>) -> FakeBackend {
        FakeBackend {
            conflicted: RefCell::new(conflicts),
            ..FakeBackend::default()
        }
    }

    #[test]
    fn a_set_with_a_conflict_is_marked_and_asks_to_be_resolved() {
        let sets = fixtures();
        let (mut runner, _) = launch_sets(with_conflicts(vec![renamed_apart(&sets)]), sets);

        assert!(
            has_text(&runner, "1 set to resolve"),
            "{:?}",
            texts(&runner)
        );
        assert!(has_text(&runner, "2 tabs · conflict"));
        assert!(has_text(&runner, "1 tab"), "a set with none is not marked");

        click(&mut runner, "Work");
        assert!(has_text(&runner, CHANGED_ELSEWHERE), "{:?}", texts(&runner));
        click(&mut runner, "Resolve");

        assert!(has_text(
            &runner,
            r#"name: "Work" here, "Job" on another device"#
        ));
        for choice in ["Keep mine", "Keep theirs", "Keep both"] {
            assert!(has_text(&runner, choice), "{choice}: {:?}", texts(&runner));
        }
    }

    #[test]
    fn keep_theirs_shows_their_version_and_clears_the_marks() {
        let sets = fixtures();
        let work = sets[1].id;
        let backend = with_conflicts(vec![renamed_apart(&sets)]);
        let mut after = sets.clone();
        after[1].name = "Job".into();
        *backend.after_resolve.borrow_mut() = Some(after);
        let (mut runner, backend) = launch_sets(backend, sets);
        click(&mut runner, "Work");
        click(&mut runner, "Resolve");

        click(&mut runner, "Keep theirs");

        assert_eq!(*backend.resolved.borrow(), [(work, Keep::Theirs)]);
        assert!(has_text(&runner, "Resolved Job"), "{:?}", texts(&runner));
        assert!(!has_text(&runner, "1 set to resolve"));
        assert!(!has_text(&runner, "2 tabs · conflict"));
        click(&mut runner, "Job");
        assert!(!has_text(&runner, CHANGED_ELSEWHERE));
        assert!(
            has_text(&runner, "Job"),
            "the editor shows the settled name: {:?}",
            texts(&runner)
        );
    }

    #[test]
    fn an_open_set_shows_its_settled_version() {
        let sets = fixtures();
        let backend = with_conflicts(vec![renamed_apart(&sets)]);
        let mut after = sets.clone();
        after[1].tabs.truncate(1);
        *backend.after_resolve.borrow_mut() = Some(after);
        let (mut runner, _) = launch_sets(backend, sets);
        click(&mut runner, "Work");
        click(&mut runner, "Resolve");
        click(&mut runner, "Keep theirs");

        click(&mut runner, "Work");

        assert!(has_text(&runner, "1 tab"), "{:?}", texts(&runner));
        assert!(!has_text(&runner, "https://b.example/"));
    }

    #[test]
    fn keep_both_saves_theirs_as_a_new_set() {
        let sets = fixtures();
        let work = sets[1].id;
        let copy = set("Job", &["https://c.example/"], LaunchTarget::default());
        let backend = FakeBackend {
            copy: Some(copy.clone()),
            ..with_conflicts(vec![renamed_apart(&sets)])
        };
        let mut after = sets.clone();
        after.push(copy);
        *backend.after_resolve.borrow_mut() = Some(after);
        let (mut runner, backend) = launch_sets(backend, sets);
        click(&mut runner, "1 set to resolve");

        click(&mut runner, "Keep both");

        assert_eq!(*backend.resolved.borrow(), [(work, Keep::Both)]);
        assert!(
            has_text(&runner, "Resolved Work and saved their version as Job"),
            "{:?}",
            texts(&runner)
        );
        assert!(has_text(&runner, "Job"));
        assert!(has_text(&runner, "Work"));
    }

    #[test]
    fn a_set_deleted_here_and_edited_elsewhere_can_be_brought_back() {
        let sets = fixtures();
        let mut gone = set("Old", &["https://o.example/"], LaunchTarget::default());
        gone.deleted = true;
        let backend = with_conflicts(vec![SetConflicts {
            set: gone.clone(),
            conflicts: vec![Conflict::Deleted { here: true }],
        }]);
        let mut after = sets.clone();
        after.push(TabSet {
            deleted: false,
            ..gone.clone()
        });
        *backend.after_resolve.borrow_mut() = Some(after);
        let (mut runner, backend) = launch_sets(backend, sets);
        assert!(!has_text(&runner, "Old"), "a deleted set is not listed");

        click(&mut runner, "1 set to resolve");
        assert!(has_text(&runner, "Old"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "deleted here, edited on another device"));
        click(&mut runner, "Keep theirs");

        assert_eq!(*backend.resolved.borrow(), [(gone.id, Keep::Theirs)]);
        assert!(has_text(&runner, "Old"), "it is back: {:?}", texts(&runner));
    }

    #[test]
    fn conflicts_brought_by_a_sync_show_up() {
        let sets = fixtures();
        let (mut runner, backend) = launch_sets(FakeBackend::default(), sets.clone());
        assert!(!has_text(&runner, "1 set to resolve"));

        *backend.conflicted.borrow_mut() = vec![renamed_apart(&sets)];
        sync_brings(&mut runner, &backend, sets);

        assert!(
            has_text(&runner, "1 set to resolve"),
            "{:?}",
            texts(&runner)
        );
        assert!(has_text(&runner, "2 tabs · conflict"));
    }

    #[test]
    fn the_last_conflict_resolved_leaves_the_resolve_pane() {
        let sets = fixtures();
        let backend = with_conflicts(vec![renamed_apart(&sets)]);
        *backend.after_resolve.borrow_mut() = Some(sets.clone());
        let (mut runner, _) = launch_sets(backend, sets);
        click(&mut runner, "1 set to resolve");

        click(&mut runner, "Keep mine");

        assert!(!has_text(&runner, "Keep mine"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "Select a set or create one"));
    }

    #[test]
    fn deletes_a_set_after_confirming() {
        let sets = fixtures();
        let work = sets[1].id;
        let (mut runner, backend) = launch_sets(FakeBackend::default(), sets);
        click(&mut runner, "Work");

        click(&mut runner, "Delete");
        assert!(backend.deleted.borrow().is_empty(), "asks first");

        click(&mut runner, "Confirm delete");

        assert_eq!(*backend.deleted.borrow(), [work]);
        assert!(!has_text(&runner, "Work"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "Deleted Work"));
        assert!(has_text(&runner, "Select a set or create one"));
        assert!(has_text(&runner, "Reading"), "other sets stay");
    }

    #[test]
    fn delete_can_be_called_off() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        click(&mut runner, "Delete");
        click(&mut runner, "Keep");

        assert!(backend.deleted.borrow().is_empty());
        assert!(has_text(&runner, "Delete"), "back to the normal actions");
        assert!(has_text(&runner, "2 tabs"));
    }

    #[test]
    fn shows_delete_errors_and_keeps_the_set() {
        let (mut runner, _) = launch_with(FakeBackend {
            delete_error: Some("database is locked".into()),
            ..FakeBackend::default()
        });
        click(&mut runner, "Work");

        click(&mut runner, "Delete");
        click(&mut runner, "Confirm delete");

        assert!(has_text(
            &runner,
            "Could not delete Work: database is locked"
        ));
        assert!(has_text(&runner, "2 tabs"));
    }

    fn launch_sync(backend: FakeBackend) -> (TestingRunner, Rc<FakeBackend>) {
        let (mut runner, backend) = launch_with(backend);
        open_settings(&mut runner, "Sync");
        (runner, backend)
    }

    fn with_token(token: KeyringToken) -> FakeBackend {
        let backend = FakeBackend::default();
        backend.sync.borrow_mut().token = token;
        backend
    }

    /// The one switch on screen: whether it is on, and where to click it.
    fn the_switch(runner: &TestingRunner) -> (bool, (f64, f64)) {
        let switches = runner.find_many(|node, element| {
            let a11y = element.accessibility();
            (a11y.builder.role() == AccessibilityRole::Switch).then(|| {
                let on = a11y.builder.toggled() == Some(true.into());
                let center = node.layout().area.center();
                (on, (center.x as f64, center.y as f64))
            })
        });
        assert_eq!(switches.len(), 1, "one switch");
        switches[0]
    }

    fn turn_sync_on(runner: &mut TestingRunner) {
        let (on, at) = the_switch(runner);
        assert!(!on);
        runner.click_cursor(at);
        runner.poll_n(Duration::from_millis(1), 3);
    }

    /// A backend whose sync is on, with one device in `status`.
    fn syncing_with(activity: SyncActivity, status: PeerStatus) -> FakeBackend {
        let backend = FakeBackend::default();
        backend.activity.send_replace(activity);
        backend
            .statuses
            .send_replace(HashMap::from([("ffff0000".to_owned(), status)]));
        backend
    }

    fn synced_now() -> PeerStatus {
        PeerStatus {
            last_sync: Some(chrono::Utc::now()),
            error: None,
        }
    }

    /// Whether `text` shows in the sidebar.
    fn in_sidebar(runner: &TestingRunner, text: &str) -> bool {
        runner
            .find_many(|node, element| {
                let label = Label::try_downcast(element)?;
                (label.text == text && node.layout().area.max_x() <= 260.).then_some(())
            })
            .len()
            == 1
    }

    #[test]
    fn the_sync_indicator_is_hidden_while_sync_is_off() {
        let (runner, _) = launch_with(syncing_with(SyncActivity::Off, synced_now()));

        assert!(!in_sidebar(&runner, "Synced just now"));
        assert!(!in_sidebar(&runner, "Syncing…"));
    }

    #[test]
    fn the_sync_indicator_follows_each_sync() {
        let (mut runner, backend) = launch_with(syncing_with(SyncActivity::Idle, synced_now()));
        assert!(in_sidebar(&runner, "Synced just now"));

        backend.activity.send_replace(SyncActivity::Syncing);
        runner.poll_n(Duration::from_millis(1), 3);
        assert!(in_sidebar(&runner, "Syncing…"));
        assert!(!in_sidebar(&runner, "Synced just now"));

        backend.activity.send_replace(SyncActivity::Idle);
        runner.poll_n(Duration::from_millis(1), 3);
        assert!(in_sidebar(&runner, "Synced just now"));

        backend.activity.send_replace(SyncActivity::Off);
        runner.poll_n(Duration::from_millis(1), 3);
        assert!(!in_sidebar(&runner, "Synced just now"), "turned off");
    }

    #[test]
    fn the_sync_indicator_says_when_nothing_synced_yet() {
        let backend = FakeBackend::default();
        backend.activity.send_replace(SyncActivity::Idle);

        let (runner, _) = launch_with(backend);

        assert!(in_sidebar(&runner, "Not synced yet"));
    }

    #[test]
    fn the_sync_indicator_tells_why_a_sync_failed() {
        let failed = PeerStatus {
            error: Some("offline or out of reach".into()),
            ..synced_now()
        };
        let (mut runner, backend) = launch_with(syncing_with(SyncActivity::Idle, failed));
        assert!(in_sidebar(
            &runner,
            "Could not sync: offline or out of reach"
        ));

        backend
            .activity
            .send_replace(SyncActivity::Failed("no keyring".into()));
        runner.poll_n(Duration::from_millis(1), 3);
        assert!(in_sidebar(&runner, "Could not sync: no keyring"));
    }

    #[test]
    fn the_sync_indicator_shows_the_latest_sync_of_all_devices() {
        let backend = FakeBackend::default();
        backend.activity.send_replace(SyncActivity::Idle);
        let old = PeerStatus {
            last_sync: Some(chrono::Utc::now() - chrono::Duration::hours(3)),
            error: None,
        };
        backend.statuses.send_replace(HashMap::from([
            ("aaaa".to_owned(), old),
            ("bbbb".to_owned(), synced_now()),
        ]));

        let (runner, _) = launch_with(backend);

        assert!(in_sidebar(&runner, "Synced just now"));
    }

    #[test]
    fn clicking_the_sync_indicator_opens_sync_settings() {
        let (mut runner, _) = launch_with(syncing_with(SyncActivity::Idle, synced_now()));

        click(&mut runner, "Synced just now");

        assert!(has_text(
            &runner,
            "Sync is off. Quiver makes no network connections."
        ));
        assert!(has_text(&runner, "About"), "on the Settings page");
    }

    const RELAY_FIELD: &str = "https://relay.example.com";
    const TOKEN_FIELD: &str = "Relay token";
    const TOKEN_SAVED: &str = "A token is saved in the system keyring.";

    #[test]
    fn sync_is_off_until_turned_on() {
        let (mut runner, _) = launch_sync(FakeBackend::default());

        assert!(!the_switch(&runner).0);
        assert!(has_text(
            &runner,
            "Sync is off. Quiver makes no network connections."
        ));
        assert!(!has_text(&runner, RELAY_FIELD), "no relay while off");
        assert!(!has_text(&runner, "Test connection"));

        turn_sync_on(&mut runner);

        assert!(the_switch(&runner).0);
        assert!(!has_text(
            &runner,
            "Sync is off. Quiver makes no network connections."
        ));
        assert!(has_text(&runner, RELAY_FIELD));
        assert!(has_text(&runner, TOKEN_FIELD), "asks for the token");
    }

    #[test]
    fn without_a_keyring_sync_is_disabled() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Unavailable(
            "no D-Bus session".into(),
        )));

        assert!(has_text(&runner, "No system keyring"));
        assert!(has_text(
            &runner,
            "Sync needs the system keyring to keep the relay token safe (no D-Bus session). \
             Install or unlock a keyring, such as GNOME Keyring or KWallet, then open this screen again."
        ));

        let (_, at) = the_switch(&runner);
        runner.click_cursor(at);
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(!the_switch(&runner).0, "the switch does not turn on");
        assert!(!has_text(&runner, RELAY_FIELD));
        assert!(!has_text(&runner, "Save"));
        assert_eq!(backend.sync.borrow().settings, SyncSettings::default());
    }

    #[test]
    fn asks_for_the_token_once_and_keeps_it_in_the_keyring() {
        let (mut runner, backend) = launch_sync(FakeBackend::default());

        turn_sync_on(&mut runner);
        type_into(&mut runner, RELAY_FIELD, 0, 0, "relay.example.com");
        type_into(&mut runner, TOKEN_FIELD, 0, 0, "s3cret");
        assert!(
            !texts(&runner).iter().any(|t| t.contains("s3cret")),
            "the token is hidden"
        );
        click(&mut runner, "Save");

        let saved = backend.sync.borrow().settings.clone();
        assert!(saved.enabled);
        assert_eq!(
            saved.relay.map(String::from).as_deref(),
            Some("https://relay.example.com/")
        );
        assert_eq!(*backend.tokens.borrow(), ["s3cret"]);
        assert!(has_text(&runner, "Saved sync settings"));
        assert!(has_text(&runner, TOKEN_SAVED));
        assert!(!has_text(&runner, TOKEN_FIELD), "not asked again");
        assert!(has_text(&runner, "Change token"));
        assert!(has_text(&runner, "Remove token"));
    }

    #[test]
    fn a_saved_token_is_not_asked_for_again() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));

        turn_sync_on(&mut runner);
        assert!(!has_text(&runner, TOKEN_FIELD));
        type_into(&mut runner, RELAY_FIELD, 0, 0, "https://relay.example.com");
        click(&mut runner, "Save");

        assert!(backend.tokens.borrow().is_empty());
        assert_eq!(backend.sync.borrow().token, KeyringToken::Saved);
        assert!(backend.sync.borrow().settings.enabled);
    }

    #[test]
    fn a_saved_token_can_be_changed() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);

        click(&mut runner, "Change token");
        type_into(&mut runner, TOKEN_FIELD, 0, 0, "n3w");
        click(&mut runner, "Save");

        assert_eq!(*backend.tokens.borrow(), ["n3w"]);
        assert!(has_text(&runner, TOKEN_SAVED));
        assert!(!has_text(&runner, TOKEN_FIELD));
    }

    #[test]
    fn changing_the_token_can_be_cancelled() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);

        click(&mut runner, "Change token");
        type_into(&mut runner, TOKEN_FIELD, 0, 0, "oops");
        click(&mut runner, "Keep current token");
        click(&mut runner, "Save");

        assert!(backend.tokens.borrow().is_empty());
        assert!(has_text(&runner, TOKEN_SAVED));
    }

    #[test]
    fn a_saved_token_can_be_removed() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);

        click(&mut runner, "Remove token");
        assert_eq!(backend.forgotten.get(), 0, "asks first");

        click(&mut runner, "Confirm remove");

        assert_eq!(backend.forgotten.get(), 1);
        assert!(!has_text(&runner, TOKEN_SAVED));
        assert!(has_text(&runner, "Removed the token from the keyring"));
        assert!(has_text(&runner, TOKEN_FIELD), "asks for a new one");
    }

    #[test]
    fn token_removal_can_be_called_off() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);

        click(&mut runner, "Remove token");
        click(&mut runner, "Keep");

        assert_eq!(backend.forgotten.get(), 0);
        assert!(has_text(&runner, TOKEN_SAVED));
        assert!(has_text(&runner, "Remove token"));
    }

    #[test]
    fn a_relay_that_is_not_http_is_not_saved() {
        let (mut runner, backend) = launch_sync(FakeBackend::default());
        turn_sync_on(&mut runner);

        type_into(&mut runner, RELAY_FIELD, 0, 0, "ftp://relay.example.com");
        submit(&mut runner);

        assert!(has_text(
            &runner,
            "relay URL must start with http:// or https://"
        ));
        assert_eq!(backend.sync.borrow().settings, SyncSettings::default());
    }

    const QUEUE_FIELD: &str = "https://queue.example.com (optional)";

    #[test]
    fn a_queue_url_is_saved_with_the_relay() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        assert!(!has_text(&runner, QUEUE_FIELD), "no queue while off");
        turn_sync_on(&mut runner);

        type_into(&mut runner, QUEUE_FIELD, 0, 0, "queue.example.com");
        click(&mut runner, "Save");

        let saved = backend.sync.borrow().settings.clone();
        assert_eq!(
            saved.queue.map(String::from).as_deref(),
            Some("https://queue.example.com/")
        );
        assert!(has_text(&runner, "Saved sync settings"));
    }

    #[test]
    fn a_saved_queue_url_shows_in_its_field() {
        let backend = with_token(KeyringToken::Saved);
        {
            let mut sync = backend.sync.borrow_mut();
            sync.settings.enabled = true;
            sync.settings.queue = Some("https://queue.example.com/".parse().unwrap());
        }
        let (runner, _) = launch_sync(backend);

        assert!(has_text(&runner, "https://queue.example.com/"));
    }

    #[test]
    fn a_queue_that_is_not_http_is_not_saved() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);

        type_into(&mut runner, QUEUE_FIELD, 0, 0, "ftp://queue.example.com");
        click(&mut runner, "Save");

        assert!(has_text(
            &runner,
            "queue URL must start with http:// or https://"
        ));
        assert_eq!(backend.sync.borrow().settings, SyncSettings::default());
    }

    #[test]
    fn test_connection_shows_how_it_went() {
        let (mut runner, backend) = launch_sync(with_token(KeyringToken::Saved));
        turn_sync_on(&mut runner);
        type_into(&mut runner, RELAY_FIELD, 0, 0, "relay.example.com");

        click(&mut runner, "Test connection");

        assert_eq!(
            *backend.tested.borrow(),
            [("https://relay.example.com/".parse().unwrap(), None)],
            "no typed token: the saved one is used"
        );
        assert!(
            has_text(&runner, "Connected to relay.example.com in 120 ms"),
            "{:?}",
            texts(&runner)
        );

        let (mut runner, backend) = launch_sync(FakeBackend {
            relay_result: Err("the relay rejected the token: bad token".into()),
            ..FakeBackend::default()
        });
        turn_sync_on(&mut runner);
        type_into(&mut runner, RELAY_FIELD, 0, 0, "relay.example.com");
        type_into(&mut runner, TOKEN_FIELD, 0, 0, "typo");
        click(&mut runner, "Test connection");

        assert_eq!(backend.tested.borrow()[0].1.as_deref(), Some("typo"));
        assert!(has_text(&runner, "the relay rejected the token: bad token"));
    }

    #[test]
    fn test_connection_needs_a_relay() {
        let (mut runner, backend) = launch_sync(FakeBackend::default());
        turn_sync_on(&mut runner);

        click(&mut runner, "Test connection");

        assert!(backend.tested.borrow().is_empty());
        assert!(has_text(&runner, "Enter a relay URL to test"));
    }

    #[test]
    fn sync_settings_that_cannot_be_read_are_reported() {
        let (runner, _) = launch_sync(FakeBackend {
            sync_error: Some("database is locked".into()),
            ..FakeBackend::default()
        });

        assert!(has_text(
            &runner,
            "Could not read sync settings: database is locked"
        ));
    }

    /// Sync is on and saved, with `devices` paired.
    fn with_devices(devices: Vec<Device>) -> FakeBackend {
        let backend = with_token(KeyringToken::Saved);
        backend.sync.borrow_mut().settings.enabled = true;
        *backend.devices.borrow_mut() = devices;
        backend
    }

    const PAIR_FIELD: &str = "Paste a ticket from the other device";

    #[test]
    fn devices_show_how_the_last_sync_went() {
        let synced = PeerStatus {
            last_sync: Some(chrono::Utc::now() - chrono::Duration::minutes(5)),
            error: None,
        };
        let failed = PeerStatus {
            last_sync: None,
            error: Some("offline or out of reach".into()),
        };
        let (runner, _) = launch_sync(with_devices(vec![
            device("aaaa1111", Some("Laptop"), synced),
            device("bbbb2222", Some("Desk"), failed),
            device("cccc3333dddd", None, PeerStatus::default()),
        ]));

        for text in [
            "Devices",
            "Laptop",
            "Synced 5 min ago",
            "Desk",
            "Could not sync: offline or out of reach",
            "Device cccc3333",
            "Not synced yet",
        ] {
            assert!(has_text(&runner, text), "{text:?} in {:?}", texts(&runner));
        }
    }

    #[test]
    fn devices_wait_until_sync_is_saved_on() {
        let (mut runner, _) = launch_sync(with_token(KeyringToken::Saved));
        assert!(!has_text(&runner, "Add a device"));

        turn_sync_on(&mut runner);
        assert!(!has_text(&runner, "Add a device"), "not saved yet");

        click(&mut runner, "Save");
        assert!(has_text(&runner, "Devices"));
        assert!(has_text(&runner, "No other devices yet."));
        assert!(has_text(&runner, "Add a device"));
    }

    #[test]
    fn adding_a_device_shows_a_ticket_to_copy() {
        let (mut runner, backend) = launch_sync(with_devices(vec![]));

        click(&mut runner, "Add a device");

        assert!(has_text(&runner, TICKET), "{:?}", texts(&runner));
        assert!(has_text(
            &runner,
            "Paste this ticket on the other device. It works once, for 10 minutes."
        ));
        click(&mut runner, "Copy");
        assert_eq!(*backend.copied.borrow(), [TICKET]);
        assert!(has_text(&runner, "Copied the ticket"));
    }

    #[test]
    fn a_ticket_that_takes_a_while_still_shows_up() {
        let (mut runner, backend) = launch_sync(with_devices(vec![]));
        backend.hold.set(true);

        click(&mut runner, "Add a device");
        assert!(
            has_text(&runner, "Making a ticket…"),
            "{:?}",
            texts(&runner)
        );
        backend.release();
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(has_text(&runner, TICKET), "{:?}", texts(&runner));
    }

    #[test]
    fn a_pairing_that_takes_a_while_still_finishes() {
        let (mut runner, backend) = launch_sync(with_devices(vec![]));
        backend.hold.set(true);

        type_into(&mut runner, PAIR_FIELD, 0, 0, TICKET);
        click(&mut runner, "Pair");
        assert!(has_text(&runner, "Pairing…"), "{:?}", texts(&runner));
        backend.release();
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(
            has_text(&runner, "Paired with Laptop"),
            "{:?}",
            texts(&runner)
        );
    }

    #[test]
    fn a_ticket_that_cannot_be_made_is_reported() {
        let (mut runner, _) = launch_sync(FakeBackend {
            ticket: Err("sync is off".into()),
            ..with_devices(vec![])
        });

        click(&mut runner, "Add a device");

        assert!(has_text(&runner, "Could not make a ticket: sync is off"));
    }

    #[test]
    fn pairing_with_a_ticket_lists_the_device() {
        let (mut runner, backend) = launch_sync(with_devices(vec![]));

        type_into(&mut runner, PAIR_FIELD, 0, 0, &format!(" {TICKET} "));
        click(&mut runner, "Pair");

        assert_eq!(*backend.joined.borrow(), [TICKET]);
        assert!(has_text(&runner, "Paired with Laptop"));
        assert!(has_text(&runner, "Laptop"));
        assert!(has_text(&runner, "Not synced yet"));
        assert!(has_text(&runner, PAIR_FIELD), "the field is cleared");
    }

    #[test]
    fn a_ticket_is_also_redeemed_with_enter() {
        let (mut runner, backend) = launch_sync(with_devices(vec![]));

        type_into(&mut runner, PAIR_FIELD, 0, 0, TICKET);
        submit(&mut runner);

        assert_eq!(*backend.joined.borrow(), [TICKET]);
    }

    #[test]
    fn a_bad_or_missing_ticket_is_reported() {
        let (mut runner, backend) = launch_sync(FakeBackend {
            join_result: Err("this is not a Quiver pairing ticket".into()),
            ..with_devices(vec![])
        });

        click(&mut runner, "Pair");
        assert!(backend.joined.borrow().is_empty());
        assert!(has_text(
            &runner,
            "Paste the ticket from the other device first"
        ));

        type_into(&mut runner, PAIR_FIELD, 0, 0, "hello");
        click(&mut runner, "Pair");
        assert!(has_text(
            &runner,
            "Could not pair: this is not a Quiver pairing ticket"
        ));
        assert!(backend.devices.borrow().is_empty());
    }

    #[test]
    fn a_device_can_be_renamed() {
        let (mut runner, backend) = launch_sync(with_devices(vec![device(
            "aaaa1111",
            Some("Laptop"),
            PeerStatus::default(),
        )]));

        click_icon(&mut runner, "Rename device", 0);
        type_into(&mut runner, "Laptop", 0, 6, "Work laptop");
        submit(&mut runner);

        assert_eq!(
            backend.devices.borrow()[0].name.as_deref(),
            Some("Work laptop")
        );
        assert!(has_text(&runner, "Work laptop"));
        assert_eq!(icons(&runner, "Rename device").len(), 1, "back to the row");
    }

    #[test]
    fn a_device_is_removed_after_confirming() {
        let (mut runner, backend) = launch_sync(with_devices(vec![device(
            "aaaa1111",
            Some("Laptop"),
            PeerStatus::default(),
        )]));

        click_icon(&mut runner, "Remove device", 0);
        assert_eq!(backend.devices.borrow().len(), 1, "asks first");
        click(&mut runner, "Confirm remove");

        assert!(backend.devices.borrow().is_empty());
        assert!(!has_text(&runner, "Laptop"));
        assert!(has_text(&runner, "No other devices yet."));
    }

    #[test]
    fn the_device_list_follows_syncs() {
        let (mut runner, backend) = launch_sync(with_devices(vec![device(
            "aaaa1111",
            Some("Laptop"),
            PeerStatus::default(),
        )]));
        assert!(has_text(&runner, "Not synced yet"));

        let synced = PeerStatus {
            last_sync: Some(chrono::Utc::now()),
            error: None,
        };
        backend.devices.borrow_mut()[0].status = synced.clone();
        backend
            .statuses
            .send_replace(HashMap::from([("aaaa1111".to_owned(), synced)]));
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(has_text(&runner, "Synced just now"), "{:?}", texts(&runner));
    }

    #[test]
    fn without_a_queue_the_devices_show_no_queue_row() {
        let (runner, _) = launch_sync(with_devices(vec![]));

        assert!(!has_text(&runner, "Change queue"));
    }

    #[test]
    fn the_devices_show_how_the_queue_is_doing() {
        let backend = with_devices(vec![]);
        backend.queue.send_replace(Some(QueueStatus {
            last_sync: Some(chrono::Utc::now() - chrono::Duration::minutes(5)),
            error: None,
        }));
        let (mut runner, backend) = launch_sync(backend);

        assert!(has_text(&runner, "Change queue"), "{:?}", texts(&runner));
        assert!(has_text(&runner, "Synced 5 min ago"));

        backend.queue.send_replace(Some(QueueStatus {
            last_sync: None,
            error: Some("offline or out of reach".into()),
        }));
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(
            has_text(&runner, "Could not sync: offline or out of reach"),
            "{:?}",
            texts(&runner)
        );
    }

    #[test]
    fn a_queue_not_reached_yet_says_so() {
        let backend = with_devices(vec![]);
        backend.queue.send_replace(Some(QueueStatus::default()));
        let (runner, _) = launch_sync(backend);

        assert!(has_text(&runner, "Change queue"));
        assert!(has_text(&runner, "Not synced yet"));
    }

    /// A set of `count` tabs, each with a page title, like a captured window.
    fn long_set(name: &str, count: usize) -> TabSet {
        let mut set = set(name, &[], LaunchTarget::default());
        set.tabs = (0..count)
            .map(|i| TabEntry {
                position: i as u32,
                title: Some(format!("Page {i} of a long research session")),
                ..TabEntry::new(
                    Url::parse(&format!("https://site{i}.example/articles/{i}?ref=quiver"))
                        .unwrap(),
                )
            })
            .collect();
        set
    }

    #[test]
    fn errors_show_in_the_main_pane_until_dismissed() {
        let (mut runner, _) = launch_capturing(Err(CaptureError::Failed(
            "no session file found for brave".into(),
        )));
        click(&mut runner, "Capture window");

        let error = "Could not capture: no session file found for brave";
        let (x, _) = center_of(&runner, error);
        assert!(x > 260., "shown right of the sidebar, at x = {x}");

        click(&mut runner, "Dismiss");
        assert!(!has_text(&runner, error), "{:?}", texts(&runner));
    }

    #[test]
    fn capture_shows_it_is_reading_the_windows() {
        let backend = FakeBackend {
            windows: Ok(vec![
                window("Docs", &["https://d.example/"], false),
                window("News", &["https://n.example/"], true),
            ]),
            ..FakeBackend::default()
        };
        backend.hold.set(true);
        let (mut runner, backend) = launch_with(backend);

        click(&mut runner, "Capture window");
        assert!(has_text(&runner, CAPTURING), "{:?}", texts(&runner));

        backend.release();
        runner.poll_n(Duration::from_millis(1), 3);
        assert!(!has_text(&runner, CAPTURING));
        assert!(has_text(&runner, "Pick a window to save as a set"));
    }

    const CAPTURING: &str = "Reading the browser windows…";

    /// Times `action` plus the event, layout and paint work it causes.
    fn timed(runner: &mut TestingRunner, what: &str, action: impl FnOnce(&mut TestingRunner)) {
        let started = std::time::Instant::now();
        action(runner);
        runner.handle_events_immediately();
        runner.sync_and_update();
        runner.render_to_surface();
        println!(
            "{what:<28} {:>8.2} ms",
            started.elapsed().as_secs_f64() * 1e3
        );
    }

    fn center_of(runner: &TestingRunner, text: &str) -> (f64, f64) {
        let centers = runner.find_many(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text.as_ref() == text).then(|| node.layout().area.center())
        });
        let center = centers.first().unwrap_or_else(|| panic!("no {text:?}"));
        (center.x as f64, center.y as f64)
    }

    /// Centre of the text input showing `text`.
    fn input_showing(runner: &TestingRunner, text: &str) -> (f64, f64) {
        let centers = runner.find_many(|node, element| {
            let paragraph = Paragraph::try_downcast(element)?;
            let shown: String = paragraph.spans.iter().map(|s| s.text.as_ref()).collect();
            (shown == text).then(|| node.layout().area.center())
        });
        let center = centers
            .first()
            .unwrap_or_else(|| panic!("no input {text:?}"));
        (center.x as f64, center.y as f64)
    }

    /// Run with `cargo test --release -p quiver-app -- --ignored --nocapture bench`.
    #[test]
    #[ignore = "benchmark"]
    fn bench_a_long_captured_set() {
        let _profile = hotpath::HotpathGuardBuilder::new("bench").build();
        let mut sets: Vec<_> = (0..60).map(|i| long_set(&format!("Set {i}"), 20)).collect();
        sets.push(long_set("Long", 500));
        let app = QuiverApp::new(Rc::new(FakeBackend::default()), sets);
        let render = move || app.render().into_element();

        let started = std::time::Instant::now();
        let (mut runner, ()) = TestingRunner::new(render, (1000., 800.).into(), |_| {}, 1.0);
        runner.sync_and_update();
        runner.render_to_surface();
        println!(
            "{:<28} {:>8.2} ms",
            "launch (61 sets)",
            started.elapsed().as_secs_f64() * 1e3
        );

        runner.scroll((130., 400.), (0., -20_000.));
        let long = center_of(&runner, "Long");
        timed(&mut runner, "open the 500-tab set", |r| {
            r.click_cursor(long)
        });
        let field = input_showing(&runner, "Long");
        timed(&mut runner, "focus the name field", |r| {
            r.click_cursor(field)
        });
        timed(&mut runner, "type one character", |r| r.write_text("x"));
        timed(&mut runner, "scroll the editor", |r| {
            r.scroll((600., 400.), (0., -2_000.))
        });
        runner.scroll((600., 400.), (0., 20_000.));
        let remove = icons(&runner, "Remove tab")[0].0;
        timed(&mut runner, "remove a tab", |r| r.click_cursor(remove));
        runner.scroll((130., 400.), (0., 20_000.));
        let first = center_of(&runner, "Set 0");
        timed(&mut runner, "switch to a 20-tab set", |r| {
            r.click_cursor(first)
        });
        assert!(
            runner
                .find_many(|_, e| Paragraph::try_downcast(e)
                    .filter(|p| p.spans.iter().any(|s| s.text.as_ref() == "Set 0")))
                .len()
                == 1,
            "the 20-tab set is open"
        );
    }

    /// Presses `Ctrl` with the character `key`, the way a shortcut arrives.
    fn press_ctrl(runner: &mut TestingRunner, key: &str) {
        runner.send_event(PlatformEvent::Keyboard {
            name: KeyboardEventName::KeyDown,
            key: Key::Character(key.into()),
            code: Code::Unidentified,
            modifiers: Modifiers::CONTROL,
        });
        runner.sync_and_update();
        runner.poll_n(Duration::from_millis(1), 3);
    }

    fn press_escape(runner: &mut TestingRunner) {
        runner.press_key(Key::Named(NamedKey::Escape));
        runner.poll_n(Duration::from_millis(1), 3);
    }

    /// `count` empty sets named "Set 0", "Set 1", …
    fn many_sets(count: usize) -> Vec<TabSet> {
        (0..count)
            .map(|i| set(&format!("Set {i}"), &[], LaunchTarget::default()))
            .collect()
    }

    /// How many set rows the sidebar has built.
    fn set_rows(runner: &TestingRunner) -> usize {
        texts(runner)
            .iter()
            .filter(|t| t.starts_with("Set "))
            .count()
    }

    #[test]
    fn the_filter_narrows_the_sets_by_name_ignoring_case() {
        let (mut runner, _) = launch();

        type_into(&mut runner, SEARCH_HINT, 0, 0, "wOR");

        assert!(in_sidebar(&runner, "Work"));
        assert!(!has_text(&runner, "Reading"));
    }

    #[test]
    fn settings_stay_at_the_bottom_with_no_sets() {
        let (runner, _) = launch_sets(FakeBackend::default(), vec![]);

        let (_, y) = input_or_label(&runner, "Settings");

        assert!(y > 700., "Settings at y = {y}");
    }

    #[test]
    fn a_filter_with_no_match_says_so() {
        let (mut runner, _) = launch();

        type_into(&mut runner, SEARCH_HINT, 0, 0, "zzz");

        assert!(has_text(&runner, "No set matches"));
        assert!(!has_text(&runner, "Work"));
    }

    #[test]
    fn a_long_list_of_sets_mounts_only_the_visible_rows_while_filtering() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), many_sets(500));

        let rows = set_rows(&runner);
        assert!(rows > 0 && rows < 40, "{rows} of 500 rows mounted");

        // "Set 1", "Set 10"…"Set 19", "Set 100"…"Set 199": 111 matches.
        type_into(&mut runner, SEARCH_HINT, 0, 0, "set 1");
        let rows = set_rows(&runner);
        assert!(rows > 0 && rows < 40, "{rows} of 111 rows mounted");
        assert!(!has_text(&runner, "Set 2"));
    }

    #[test]
    fn enter_in_the_filter_selects_the_first_match() {
        let (mut runner, _) = launch();

        type_into(&mut runner, SEARCH_HINT, 0, 0, "rea");
        submit(&mut runner);

        assert!(has_text(&runner, "https://r.example/"));
    }

    #[test]
    fn escape_in_the_filter_clears_it() {
        let (mut runner, _) = launch();
        type_into(&mut runner, SEARCH_HINT, 0, 0, "wor");

        press_escape(&mut runner);

        assert!(has_text(&runner, "Reading"));
        assert!(has_text(&runner, SEARCH_HINT), "the field is empty again");
    }

    #[test]
    fn ctrl_n_creates_and_selects_a_new_set() {
        let (mut runner, backend) = launch();

        press_ctrl(&mut runner, "n");

        assert_eq!(backend.created.borrow().len(), 1);
        input_showing(&runner, "New set");
    }

    #[test]
    fn ctrl_f_focuses_the_filter() {
        let (mut runner, _) = launch();

        press_ctrl(&mut runner, "f");
        runner.write_text("wor");
        runner.poll_n(Duration::from_millis(1), 3);

        assert!(!has_text(&runner, "Reading"));
    }

    #[test]
    fn ctrl_s_saves_the_open_set() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");
        type_into(&mut runner, "Work", 1, 4, "Jobs");

        press_ctrl(&mut runner, "s");

        assert_eq!(last_saved(&backend).name, "Jobs", "saved without waiting");
        assert!(has_text(&runner, "Saved"));
        settle(&mut runner);
        assert_eq!(
            backend.saved.borrow().len(),
            1,
            "the pause saves nothing more"
        );
    }

    #[test]
    fn ctrl_o_opens_the_selected_set() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        press_ctrl(&mut runner, "o");

        assert_eq!(backend.opened.borrow().len(), 1);
        assert!(has_text(&runner, "Opened Work in zen"));
    }

    #[test]
    fn shortcuts_for_a_set_do_nothing_without_one() {
        let (mut runner, backend) = launch();

        press_ctrl(&mut runner, "s");
        press_ctrl(&mut runner, "o");

        assert!(backend.saved.borrow().is_empty());
        assert!(backend.opened.borrow().is_empty());
    }

    #[test]
    fn escape_cancels_a_delete() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");
        click(&mut runner, "Delete");
        assert!(has_text(&runner, "Confirm delete"));

        press_escape(&mut runner);

        assert!(!has_text(&runner, "Confirm delete"));
        assert!(has_text(&runner, "Delete"));
        assert!(in_sidebar(&runner, "Work"), "nothing was deleted");
    }

    #[test]
    fn escape_closes_the_open_in_menu() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");
        click(&mut runner, "Open in…");
        let chips = texts(&runner).iter().filter(|t| *t == "Brave").count();

        press_escape(&mut runner);

        let left = texts(&runner).iter().filter(|t| *t == "Brave").count();
        assert_eq!(left, chips - 1, "only the browser chip is left");
    }

    #[test]
    fn escape_cancels_picking_a_window() {
        let (mut runner, backend) = launch_capturing(Ok(vec![
            window("Docs", &["https://d.example/"], false),
            window("News", &["https://n.example/"], true),
        ]));
        click(&mut runner, "Capture window");
        assert!(has_text(&runner, "Pick a window to save as a set"));

        press_escape(&mut runner);

        assert!(!has_text(&runner, "Pick a window to save as a set"));
        assert!(backend.created.borrow().is_empty());
    }

    #[test]
    fn hovering_a_button_shows_its_shortcut() {
        let (mut runner, _) = launch();
        click(&mut runner, "Work");

        runner.move_cursor(input_or_label(&runner, "Open"));
        runner.poll(Duration::from_millis(50), Duration::from_millis(700));
        assert!(has_text(&runner, "Ctrl+O"), "Ctrl+O on Open");
        hover_nothing(&mut runner);

        runner.move_cursor(icons(&runner, "New set")[0].0);
        runner.poll(Duration::from_millis(50), Duration::from_millis(700));
        assert!(
            has_text(&runner, NEW_SET_HINT),
            "the plus says what it does"
        );
        let left: Vec<f32> = runner.find_many(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == NEW_SET_HINT).then(|| node.layout().area.min_x())
        });
        assert!(
            left[0] >= 0.,
            "the tooltip stays in the window: x {}",
            left[0]
        );
    }

    /// Centre of the first label or paragraph (inputs render paragraphs)
    /// showing `text`.
    fn input_or_label(runner: &TestingRunner, text: &str) -> (f64, f64) {
        let centers = runner.find_many(|node, element| {
            let shown: String = Label::try_downcast(element)
                .map(|label| label.text.to_string())
                .or_else(|| {
                    Paragraph::try_downcast(element)
                        .map(|p| p.spans.iter().map(|s| s.text.as_ref()).collect())
                })?;
            (shown == text).then(|| node.layout().area.center())
        });
        let center = centers
            .first()
            .unwrap_or_else(|| panic!("no {text:?} in {:?}", texts(runner)));
        (center.x as f64, center.y as f64)
    }

    #[test]
    fn sync_settings_can_be_closed() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), Vec::new());
        open_settings(&mut runner, "Sync");
        assert!(has_text(&runner, "Sync with my other devices"));

        click(&mut runner, "Close");

        assert!(!has_text(&runner, "Sync with my other devices"));
        assert!(has_text(&runner, "Welcome to Quiver"), "home again");
    }

    #[test]
    fn escape_closes_sync_settings() {
        let (mut runner, _) = launch_sync(FakeBackend::default());

        press_escape(&mut runner);

        assert!(!has_text(&runner, "Sync with my other devices"));
    }

    #[test]
    fn new_set_is_a_plus_beside_capture_window_above_the_search() {
        let (runner, _) = launch();

        let plus = icons(&runner, "New set");
        assert_eq!(plus.len(), 1, "one plus in the sidebar");
        assert!(!has_text(&runner, "New set"), "no text label");
        let (px, py) = plus[0].0;
        let (cx, cy) = input_or_label(&runner, "Capture window");
        let (_, sy) = input_or_label(&runner, SEARCH_HINT);
        assert!((py - cy).abs() < 1., "same row: {py} vs {cy}");
        assert!(px < cx, "plus first");
        assert!(cy < sy, "above the search");
        assert_eq!(icons(&runner, "Capture").len(), 1, "capture has an icon");
    }

    #[test]
    fn about_shows_the_version_and_license() {
        let (mut runner, _) = launch();

        open_settings(&mut runner, "About");

        assert!(has_text(
            &runner,
            &format!("Version {}", crate::about::VERSION)
        ));
        assert!(has_text(&runner, "GPL-3.0-or-later"));
        assert_eq!(image_labels(&runner), ["Quiver"], "the logo");
    }

    #[test]
    fn about_opens_the_website() {
        let (mut runner, backend) = launch();
        open_settings(&mut runner, "About");

        click(&mut runner, "quiver.pinya.dev");

        assert_eq!(*backend.externals.borrow(), [crate::about::WEBSITE]);
    }

    #[test]
    fn about_shows_where_the_data_is_kept() {
        let (mut runner, backend) = launch();
        open_settings(&mut runner, "About");
        assert!(has_text(&runner, DATA_DIR));

        click(&mut runner, "Copy path");
        click(&mut runner, "Open folder");

        assert_eq!(*backend.copied.borrow(), [DATA_DIR]);
        assert_eq!(*backend.externals.borrow(), [DATA_DIR]);
    }

    #[test]
    fn about_says_when_a_link_cannot_be_opened() {
        let (mut runner, _) = launch_with(FakeBackend {
            open_external_error: Some("no xdg-open".into()),
            ..FakeBackend::default()
        });
        open_settings(&mut runner, "About");

        click(&mut runner, "quiver.pinya.dev");

        assert!(has_text(&runner, "Could not open it: no xdg-open"));
    }

    #[test]
    fn about_can_be_closed() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), Vec::new());
        open_settings(&mut runner, "About");
        assert!(has_text(&runner, "GPL-3.0-or-later"));

        click(&mut runner, "Close");

        assert!(!has_text(&runner, "GPL-3.0-or-later"));
        assert!(has_text(&runner, "Welcome to Quiver"), "home again");
    }

    #[test]
    fn escape_closes_about() {
        let (mut runner, _) = launch();
        open_settings(&mut runner, "About");

        press_escape(&mut runner);

        assert!(!has_text(&runner, "GPL-3.0-or-later"));
    }

    /// Opens Settings from the sidebar, then the `section` named.
    fn open_settings(runner: &mut TestingRunner, section: &str) {
        click(runner, "Settings");
        if section != "Sync" {
            click(runner, section);
        }
    }

    #[test]
    fn one_settings_button_replaces_sync_browsers_and_about() {
        let (runner, _) = launch();

        let (_, y) = input_or_label(&runner, "Settings");

        assert!(y > 700., "at the bottom: {y}");
        for gone in ["Sync", "Browsers", "About"] {
            assert!(!has_text(&runner, gone), "no {gone:?} button");
        }
    }

    #[test]
    fn settings_opens_on_the_sync_section() {
        let (mut runner, _) = launch();

        click(&mut runner, "Settings");

        assert!(has_text(&runner, "Sync with my other devices"));
        let (sx, sy) = input_or_label(&runner, "Sync");
        let (bx, by) = input_or_label(&runner, "Browsers");
        let (ax, ay) = input_or_label(&runner, "About");
        assert!((sy - by).abs() < 1. && (by - ay).abs() < 1., "one row");
        assert!(sx < bx && bx < ax, "Sync, Browsers, About");
    }

    #[test]
    fn settings_switches_between_sections() {
        let (mut runner, _) = launch();
        click(&mut runner, "Settings");

        click(&mut runner, "Browsers");
        assert!(has_text(&runner, "Open other browsers with xdg-open"));
        assert!(!has_text(&runner, "Sync with my other devices"));

        click(&mut runner, "About");
        assert!(has_text(&runner, "GPL-3.0-or-later"));
        assert!(!has_text(&runner, "Open other browsers with xdg-open"));

        click(&mut runner, "Sync");
        assert!(has_text(&runner, "Sync with my other devices"));
        assert!(!has_text(&runner, "GPL-3.0-or-later"));
    }

    #[test]
    fn a_section_that_cannot_load_keeps_the_current_one() {
        let (mut runner, _) = launch_with(FakeBackend {
            launch_error: Some("database is locked".into()),
            ..FakeBackend::default()
        });
        click(&mut runner, "Settings");

        click(&mut runner, "Browsers");

        assert!(has_text(&runner, "Sync with my other devices"));
        assert!(has_text(
            &runner,
            "Could not read the browser settings: database is locked"
        ));
    }
}
