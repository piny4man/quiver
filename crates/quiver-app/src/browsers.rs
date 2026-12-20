//! Browsers: which browsers Quiver supports and which are installed, and
//! what happens to a set whose browser Quiver does not support.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::{BrowserKind, LaunchSettings};
use quiver_launch::SUPPORTED_BROWSERS;

use crate::backend::Backend;
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, PAGE_PADDING};

/// Said wherever a set could open, when there is nowhere to open it.
pub const NO_BROWSER: &str =
    "No supported browser is installed. Install Zen, Firefox or Brave to open sets.";

/// The name a browser goes by on screen.
pub fn name(kind: &BrowserKind) -> String {
    match kind {
        BrowserKind::Zen => "Zen".into(),
        BrowserKind::Firefox => "Firefox".into(),
        BrowserKind::Brave => "Brave".into(),
        BrowserKind::Other(name) => name.clone(),
    }
}

#[derive(PartialEq)]
pub struct BrowsersPanel {
    settings: LaunchSettings,
    installed: Vec<BrowserKind>,
    on_close: EventHandler<()>,
    key: DiffKey,
}

impl BrowsersPanel {
    /// `settings` as saved and the supported browsers `installed`;
    /// `on_close` runs when the Close button is pressed.
    pub fn new(
        settings: LaunchSettings,
        installed: Vec<BrowserKind>,
        on_close: EventHandler<()>,
    ) -> Self {
        Self {
            settings,
            installed,
            on_close,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for BrowsersPanel {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for BrowsersPanel {
    fn render(&self) -> impl IntoElement {
        let backend = use_consume::<Rc<dyn Backend>>();
        let theme = use_theme();
        let colors = theme.read().colors.clone();
        let settings = self.settings;
        let fallback = use_state(|| settings.xdg_open_fallback);
        let mut failure = use_state(|| None::<String>);

        let on_fallback = move |on: bool| {
            let mut fallback = fallback;
            let saved = backend.save_launch_settings(&LaunchSettings {
                xdg_open_fallback: on,
            });
            match saved {
                Ok(()) => {
                    fallback.set(on);
                    failure.set(None);
                }
                Err(e) => failure.set(Some(format!("Could not save the setting: {e}"))),
            }
        };

        let caption = |text: &str| {
            label()
                .width(Size::fill())
                .color(colors.text_secondary)
                .text(text.to_owned())
        };

        let rows = SUPPORTED_BROWSERS.iter().map(|kind| {
            let installed = self.installed.contains(kind);
            rect()
                .key(kind.to_string())
                .horizontal()
                .width(Size::fill())
                .content(Content::Flex)
                .spacing(GAP)
                .child(label().width(Size::flex(1.)).text(name(kind)))
                .child(if installed {
                    label().text("Installed")
                } else {
                    label().color(colors.text_secondary).text("Not installed")
                })
        });

        let body = rect()
            .width(Size::fill())
            .padding(PAGE_PADDING)
            .spacing(GAP_SECTION)
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(label().width(Size::flex(1.)).title().text("Browsers"))
                    .child(
                        TooltipContainer::new(Tooltip::new_text("Esc")).child(
                            Button::new()
                                .flat()
                                .on_press({
                                    let on_close = self.on_close.clone();
                                    move |_: Event<PressEventData>| on_close.call(())
                                })
                                .child("Close"),
                        ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(GAP_SMALL)
                    .child(caption("Quiver opens sets in these browsers."))
                    .children(rows)
                    .maybe_child(
                        self.installed
                            .is_empty()
                            .then(|| label().color(colors.error).text(NO_BROWSER)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(GAP_SMALL)
                    .child(
                        rect()
                            .horizontal()
                            .cross_align(Alignment::Center)
                            .spacing(GAP)
                            .child(Switch::new(WritableSetter::new(fallback, on_fallback)))
                            .child("Open other browsers with xdg-open"),
                    )
                    .child(caption(
                        "A set meant for a browser Quiver does not support opens in the \
                         first installed one above. Turn this on to hand it to the system \
                         instead, one tab at a time.",
                    ))
                    .maybe_child(
                        failure
                            .read()
                            .clone()
                            .map(|text| label().color(colors.error).text(text)),
                    ),
            );

        ScrollView::new().expanded().child(body)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
