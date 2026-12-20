//! About: the version, the license, the website and where Quiver keeps
//! its data.

use std::rc::Rc;

use freya::prelude::*;

use crate::backend::Backend;
use crate::desktop;
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, GAP_TIGHT, PAGE_PADDING};

/// The app version, from the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Quiver's website.
pub const WEBSITE: &str = "https://quiver.pinya.dev";

const LICENSE: &str = "GPL-3.0-or-later";

const LOGO_SIZE: f32 = 64.;

#[derive(PartialEq)]
pub struct AboutPanel {
    on_close: EventHandler<()>,
    key: DiffKey,
}

impl AboutPanel {
    /// `on_close` runs when the Close button is pressed.
    pub fn new(on_close: EventHandler<()>) -> Self {
        Self {
            on_close,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for AboutPanel {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AboutPanel {
    fn render(&self) -> impl IntoElement {
        let backend = use_consume::<Rc<dyn Backend>>();
        let theme = use_theme();
        let colors = theme.read().colors.clone();
        // What the last button did: `Ok` for news, `Err` for a failure.
        let mut feedback = use_state(|| None::<Result<String, String>>);

        let folder = backend.data_dir().display().to_string();
        let open = {
            let backend = backend.clone();
            move |target: String| {
                let failed = backend.open_external(&target).err();
                feedback.set(failed.map(|e| Err(format!("Could not open it: {e}"))));
            }
        };
        let on_website = {
            let mut open = open.clone();
            move |_: Event<PressEventData>| open(WEBSITE.to_owned())
        };
        let on_open_folder = {
            let mut open = open.clone();
            let folder = folder.clone();
            move |_: Event<PressEventData>| open(folder.clone())
        };
        let on_copy = {
            let folder = folder.clone();
            move |_: Event<PressEventData>| {
                feedback.set(Some(match backend.copy(folder.clone()) {
                    Ok(()) => Ok("Path copied".into()),
                    Err(e) => Err(format!("Could not copy the path: {e}")),
                }));
            }
        };
        let note = feedback.read().clone().map(|result| match result {
            Ok(text) => label().color(colors.text_secondary).text(text),
            Err(text) => label().color(colors.error).text(text),
        });

        let section = |title: &str| {
            rect()
                .width(Size::fill())
                .spacing(GAP_SMALL)
                .child(label().subtitle().text(title.to_owned()))
        };
        let caption = |text: &str| {
            label()
                .width(Size::fill())
                .color(colors.text_secondary)
                .text(text.to_owned())
        };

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
                    .child(label().width(Size::flex(1.)).title().text("About"))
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
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(GAP_SECTION)
                    .child(
                        SvgViewer::new(desktop::SVG)
                            .width(Size::px(LOGO_SIZE))
                            .height(Size::px(LOGO_SIZE))
                            .a11y_alt("Quiver"),
                    )
                    .child(
                        rect()
                            .spacing(GAP_TIGHT)
                            .child(label().title().text("Quiver"))
                            .child(
                                label()
                                    .caption()
                                    .color(colors.text_secondary)
                                    .text(format!("Version {VERSION}")),
                            ),
                    ),
            )
            .child(caption(
                "Save sets of browser tabs and open each set in one browser window.",
            ))
            .child(
                section("License")
                    .child(label().text(LICENSE))
                    .child(caption(
                        "Quiver is free software: you can share and change it under the \
                         GNU General Public License, version 3 or later.",
                    )),
            )
            .child(
                section("Website").child(
                    Button::new()
                        .outline()
                        .on_press(on_website)
                        .child("quiver.pinya.dev"),
                ),
            )
            .child(
                section("Your data")
                    .child(caption(
                        "Your sets, devices and sync settings are kept in this folder. \
                         Back it up to keep them. The relay token stays in the system keyring.",
                    ))
                    .child(label().width(Size::fill()).text(folder))
                    .child(
                        rect()
                            .horizontal()
                            .spacing(GAP)
                            .child(Button::new().outline().on_press(on_copy).child("Copy path"))
                            .child(
                                Button::new()
                                    .outline()
                                    .on_press(on_open_folder)
                                    .child("Open folder"),
                            ),
                    ),
            )
            .maybe_child(note);

        ScrollView::new().expanded().child(body)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
