use std::sync::OnceLock;
use std::time::Instant;

use freya::prelude::*;

const ITEM_COUNT: usize = 50;

static STARTED: OnceLock<Instant> = OnceLock::new();
static FIRST_RENDER: OnceLock<()> = OnceLock::new();

fn main() {
    STARTED.get_or_init(Instant::now);
    launch(
        LaunchConfig::new().with_window(
            WindowConfig::new(app)
                .with_title("Quiver — Freya spike")
                .with_size(480., 640.),
        ),
    )
}

/// Logs time from `main` to the first `app` render (spike metric, not first paint).
fn report_first_render() {
    if let Some(started) = STARTED.get() {
        FIRST_RENDER.get_or_init(|| eprintln!("first render after {:?}", started.elapsed()));
    }
}

fn app() -> impl IntoElement {
    report_first_render();
    use_init_theme(dark_theme);
    let draft = use_state(String::new);

    rect()
        .expanded()
        .content(Content::Flex)
        .theme_background()
        .theme_color()
        .padding(12.)
        .spacing(12.)
        .child(Input::new(draft).placeholder("Type a set…"))
        .child(label().text(format!("You typed: {}", draft.read())))
        .child(
            ScrollView::new()
                .height(Size::flex(1.))
                .children((1..=ITEM_COUNT).map(|i| {
                    rect()
                        .key(i)
                        .width(Size::fill())
                        .padding(8.)
                        .child(label().text(format!("Item {i}")))
                })),
        )
}

#[cfg(test)]
mod tests {
    use freya_testing::prelude::*;

    use super::*;

    fn has_label(runner: &TestingRunner, text: &str) -> bool {
        runner
            .find(|_, element| Label::try_downcast(element).filter(|l| l.text == text))
            .is_some()
    }

    #[test]
    fn renders_all_list_items() {
        let mut runner = launch_test(app);
        runner.sync_and_update();

        let rows = runner.find_many(|_, element| {
            Label::try_downcast(element).filter(|l| l.text.starts_with("Item "))
        });
        assert_eq!(rows.len(), ITEM_COUNT);
        assert!(has_label(&runner, "Item 1"));
        assert!(has_label(&runner, &format!("Item {ITEM_COUNT}")));
    }

    #[test]
    fn typed_text_is_echoed() {
        let mut runner = launch_test(app);
        runner.sync_and_update();

        runner.click_cursor((30., 30.));
        runner.write_text("Warm-up 3x10");
        runner.sync_and_update();

        assert!(has_label(&runner, "You typed: Warm-up 3x10"));
    }
}
