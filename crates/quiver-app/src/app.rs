//! App root: the list of sets on the left, the editor on the right, and a
//! status line for save and open results.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::TabSet;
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

        use_side_effect(move || {
            theme.set(preferred_theme.read().to_theme());
        });

        let on_new = {
            let backend = self.backend.clone();
            move |_: Event<PressEventData>| {
                let name = next_new_name(&sets.peek());
                match backend.create(&name) {
                    Ok(set) => {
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
            let on_select = move |_: Event<PressEventData>| selected.set(Some(id));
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
        let main = match editing {
            Some(set) => Editor::new(set.clone(), on_save, on_open)
                .key(set.id)
                .into_element(),
            None => rect()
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
    let taken = |name: &str| sets.iter().any(|s| s.name == name);
    std::iter::once("New set".to_owned())
        .chain((2..).map(|n| format!("New set {n}")))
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
    use url::Url;

    use super::*;
    use crate::backend::OpenFuture;

    #[derive(Default)]
    struct FakeBackend {
        created: RefCell<Vec<String>>,
        saved: RefCell<Vec<TabSet>>,
        opened: RefCell<Vec<TabSet>>,
        save_error: Option<String>,
    }

    impl Backend for FakeBackend {
        fn create(&self, name: &str) -> Result<TabSet, String> {
            self.created.borrow_mut().push(name.to_owned());
            Ok(set(name, &[], LaunchTarget::default()))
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

        assert_eq!(*backend.created.borrow(), ["New set"]);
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
}
