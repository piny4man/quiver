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
    fn render(&self) -> impl IntoElement {
        let preferred_theme = Platform::get().current_window().preferred_theme;
        let mut theme = use_init_theme(|| preferred_theme.peek().to_theme());
        let mut sets = use_state(|| self.sets.clone());
        let mut selected = use_state(|| None::<Uuid>);
        let mut status = use_state(|| None::<Status>);
        let mut picking = use_state(|| None::<Vec<Window>>);

        use_side_effect(move || {
            theme.set(preferred_theme.read().to_theme());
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

        let rows = sets.read().clone().into_iter().map(|set| {
            let id = set.id;
            let on_select = move |_: Event<PressEventData>| {
                picking.set(None);
                selected.set(Some(id));
            };
            let row = Button::new().key(id).expanded().on_press(on_select).child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .cross_align(Alignment::Center)
                    .spacing(10.)
                    .child(palette::dot(set.color.as_deref(), colors.border))
                    .child(
                        rect()
                            .child(label().max_lines(1).text(set.name.clone()))
                            .child(
                                label()
                                    .caption()
                                    .color(colors.text_secondary)
                                    .text(tab_count(set.tabs.len())),
                            ),
                    ),
            );
            if current == Some(id) {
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
            (None, Some(set)) => Editor::new(set.clone(), on_save, on_open)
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
        save_error: Option<String>,
        windows: Result<Vec<Window>, String>,
    }

    impl Default for FakeBackend {
        fn default() -> Self {
            Self {
                created: RefCell::default(),
                saved: RefCell::default(),
                opened: RefCell::default(),
                save_error: None,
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
        let backend = Rc::new(backend);
        let app = QuiverApp::new(backend.clone(), fixtures());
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
}
