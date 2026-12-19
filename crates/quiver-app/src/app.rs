//! App root: the list of sets on the left, the editor (or the window
//! picker while capturing) on the right, and a status line for results.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::TabSet;
use quiver_launch::Window;
use uuid::Uuid;

use crate::backend::Backend;
use crate::editor::Editor;
use crate::palette;
use crate::theme::quiver_theme;

/// One sidebar row: what the list shows of a set.
#[derive(Clone, PartialEq)]
struct SetSummary {
    id: Uuid,
    name: String,
    color: Option<String>,
    tabs: usize,
}

/// Result of the last action, shown under the set list.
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
        let mut sets = use_state(|| self.sets.clone());
        let mut selected = use_state(|| None::<Uuid>);
        let mut status = use_state(|| None::<Status>);
        let mut picking = use_state(|| None::<Vec<Window>>);

        // What the sidebar shows, without cloning every set's tabs.
        let summaries = use_memo(move || {
            sets.read()
                .iter()
                .map(|set| SetSummary {
                    id: set.id,
                    name: set.name.clone(),
                    color: set.color.clone(),
                    tabs: set.tabs.len(),
                })
                .collect::<Vec<_>>()
        });

        let on_new = {
            let backend = self.backend.clone();
            move |_: Event<PressEventData>| {
                let name = next_new_name(&sets.peek());
                match backend.create(&name, vec![]) {
                    Ok(set) => {
                        picking.set(None);
                        selected.set(Some(set.id));
                        sets.write().push(set);
                        status.set(None);
                    }
                    Err(e) => {
                        status.set(Some(Status::Error(format!("Could not create a set: {e}"))))
                    }
                }
            }
        };
        // Saves a captured window as a new set named after it, and selects it.
        let save_window = {
            let backend = self.backend.clone();
            Rc::new(move |window: Window| {
                // Copies of the `State` handles keep this an `Fn`.
                let (mut picking, mut status, mut selected, mut sets) =
                    (picking, status, selected, sets);
                picking.set(None);
                let name = free_name(&sets.peek(), &window.title);
                match backend.create(&name, window.tabs) {
                    Ok(set) => {
                        status.set(Some(Status::Info(format!("Captured {}", set.name))));
                        selected.set(Some(set.id));
                        sets.write().push(set);
                    }
                    Err(e) => status.set(Some(Status::Error(format!("Could not save: {e}")))),
                }
            })
        };
        let on_capture = {
            let backend = self.backend.clone();
            let save_window = save_window.clone();
            move |_: Event<PressEventData>| match backend.capture() {
                Ok(windows) if windows.is_empty() => {
                    picking.set(None);
                    status.set(Some(Status::Error(
                        "No open window has web pages to capture".into(),
                    )));
                }
                Ok(mut windows) if windows.len() == 1 => save_window(windows.remove(0)),
                Ok(windows) => {
                    status.set(None);
                    picking.set(Some(windows));
                }
                Err(e) => status.set(Some(Status::Error(format!("Could not capture: {e}")))),
            }
        };
        let on_cancel_capture = move |_: Event<PressEventData>| picking.set(None);
        let on_save = {
            let backend = self.backend.clone();
            EventHandler::new(move |set: TabSet| match backend.save(&set) {
                Ok(saved) => {
                    status.set(Some(Status::Info(format!("Saved {}", saved.name))));
                    if let Some(slot) = sets.write().iter_mut().find(|s| s.id == saved.id) {
                        *slot = saved;
                    }
                }
                Err(e) => status.set(Some(Status::Error(format!("Could not save: {e}")))),
            })
        };
        let on_delete = {
            let backend = self.backend.clone();
            EventHandler::new(move |set: TabSet| match backend.delete(set.id) {
                Ok(()) => {
                    sets.write().retain(|s| s.id != set.id);
                    selected.set_if_modified(None);
                    status.set(Some(Status::Info(format!("Deleted {}", set.name))));
                }
                Err(e) => status.set(Some(Status::Error(format!(
                    "Could not delete {}: {e}",
                    set.name
                )))),
            })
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
        let current = *selected.read();
        let editing = current.and_then(|id| sets.read().iter().find(|s| s.id == id).cloned());

        let rows = summaries.read().clone().into_iter().map(|set| {
            let id = set.id;
            let is_selected = current == Some(id);
            // The selected row sits on the accent; grey would not read there.
            let caption = if is_selected {
                colors.text_inverse
            } else {
                colors.text_secondary
            };
            let on_select = move |_: Event<PressEventData>| {
                picking.set(None);
                selected.set(Some(id));
            };
            let row = Button::new().key(id).expanded().on_press(on_select).child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(10.)
                    .child(palette::dot(set.color.as_deref(), colors.border))
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .child(
                                label()
                                    .width(Size::fill())
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(set.name),
                            )
                            .child(label().caption().color(caption).text(tab_count(set.tabs))),
                    ),
            );
            if is_selected {
                row.filled()
            } else {
                row.flat()
            }
        });
        let status_line = status.read().clone().map(|status| match status {
            Status::Info(text) => label().color(colors.text_secondary).text(text),
            Status::Error(text) => label().color(colors.error).text(text),
        });
        let windows = picking.read().clone();
        let main = match (windows, editing) {
            (Some(windows), _) => {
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
                    .padding(16.)
                    .spacing(8.)
                    .child(label().title().text("Pick a window to save as a set"))
                    .child(
                        ScrollView::new()
                            .height(Size::flex(1.))
                            .spacing(4.)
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
            (None, Some(set)) => Editor::new(set.clone(), on_save, on_open, on_delete)
                .key(set.id)
                .into_element(),
            (None, None) => rect()
                .expanded()
                .center()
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
            .theme_background()
            .theme_color()
            .child(
                rect()
                    .width(Size::px(260.))
                    .height(Size::fill())
                    .content(Content::Flex)
                    .padding(12.)
                    .spacing(8.)
                    .background(colors.surface_primary)
                    .child(
                        Button::new()
                            .filled()
                            .expanded()
                            .on_press(on_new)
                            .child("New set"),
                    )
                    .child(
                        Button::new()
                            .outline()
                            .expanded()
                            .on_press(on_capture)
                            .child("Capture window"),
                    )
                    .child(
                        ScrollView::new()
                            .height(Size::flex(1.))
                            .spacing(4.)
                            .children(rows),
                    )
                    .maybe_child(status_line),
            )
            .child(
                rect()
                    .width(Size::flex(1.))
                    .height(Size::fill())
                    .child(main),
            )
    }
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

fn tab_count(count: usize) -> String {
    match count {
        1 => "1 tab".into(),
        n => format!("{n} tabs"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use freya_testing::prelude::*;
    use quiver_core::{BrowserKind, DeviceId, LaunchTarget, TabEntry};
    use quiver_launch::Window;
    use url::Url;

    use super::*;
    use crate::backend::OpenFuture;

    struct FakeBackend {
        created: RefCell<Vec<TabSet>>,
        saved: RefCell<Vec<TabSet>>,
        opened: RefCell<Vec<TabSet>>,
        deleted: RefCell<Vec<Uuid>>,
        save_error: Option<String>,
        delete_error: Option<String>,
        windows: Result<Vec<Window>, String>,
    }

    impl Default for FakeBackend {
        fn default() -> Self {
            Self {
                created: RefCell::default(),
                saved: RefCell::default(),
                opened: RefCell::default(),
                deleted: RefCell::default(),
                save_error: None,
                delete_error: None,
                windows: Ok(vec![]),
            }
        }
    }

    impl Backend for FakeBackend {
        fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String> {
            let created = TabSet {
                tabs,
                ..set(name, &[], LaunchTarget::default())
            };
            self.created.borrow_mut().push(created.clone());
            Ok(created)
        }

        fn capture(&self) -> Result<Vec<Window>, String> {
            self.windows.clone()
        }

        fn delete(&self, id: Uuid) -> Result<(), String> {
            if let Some(error) = &self.delete_error {
                return Err(error.clone());
            }
            self.deleted.borrow_mut().push(id);
            Ok(())
        }

        fn save(&self, set: &TabSet) -> Result<TabSet, String> {
            if let Some(error) = &self.save_error {
                return Err(error.clone());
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
        click(&mut runner, "Save");

        let saved = last_saved(&backend);
        assert_eq!(saved.name, "Jobs");
        assert_eq!(saved.color.as_deref(), Some(crate::palette::SWATCHES[4].1));
        assert_eq!(saved.target.browser, Some(BrowserKind::Firefox));
        assert_eq!(saved.target.profile.as_deref(), Some("Work"));
        assert_eq!(saved.tabs.len(), 3);
        assert_eq!(saved.tabs[2].url.as_str(), "https://c.example/");
        assert!(has_text(&runner, "Saved Jobs"));
        assert!(has_text(&runner, "3 tabs"), "list follows the save");
    }

    #[test]
    fn reorders_and_removes_tabs() {
        let (mut runner, backend) = launch();
        click(&mut runner, "Work");

        click_nth(&mut runner, "Down", 0);
        click_nth(&mut runner, "Remove", 1);
        click(&mut runner, "Save");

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
        click(&mut runner, "Save");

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
        click(&mut runner, "Save");
        assert_eq!(last_saved(&backend).tabs.len(), 2);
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

        click(&mut runner, "Open in Brave");

        let opened = backend.opened.borrow();
        assert_eq!(opened[0].target.browser, Some(BrowserKind::Brave));
        assert_eq!(opened[0].target.profile, None);
        assert!(backend.saved.borrow().is_empty());
    }

    #[test]
    fn new_set_is_created_and_selected() {
        let (mut runner, backend) = launch();

        click(&mut runner, "New set");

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
    fn shows_save_errors() {
        let (mut runner, _) = launch_with(FakeBackend {
            save_error: Some("disk full".into()),
            ..FakeBackend::default()
        });
        click(&mut runner, "Work");

        click(&mut runner, "Save");

        assert!(has_text(&runner, "Could not save: disk full"));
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

    fn launch_capturing(windows: Result<Vec<Window>, String>) -> (TestingRunner, Rc<FakeBackend>) {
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
        let (mut runner, _) = launch_capturing(Err("no session file found for brave".into()));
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

    fn count_of(runner: &TestingRunner, text: &str) -> usize {
        texts(runner).iter().filter(|t| *t == text).count()
    }

    #[test]
    fn a_long_set_mounts_only_the_visible_tab_rows() {
        let (mut runner, _) = launch_sets(FakeBackend::default(), vec![long_set("Long", 500)]);

        click(&mut runner, "Long");

        let rows = count_of(&runner, "Remove");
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
        let remove = center_of(&runner, "Remove");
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
}
