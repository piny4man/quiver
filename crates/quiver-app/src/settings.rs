//! Settings: one page for Sync, Browsers and About, with a row of section
//! buttons at the top. Each section is its own panel.

use freya::prelude::*;
use quiver_core::{BrowserKind, LaunchSettings};

use crate::about::AboutPanel;
use crate::backend::SyncState;
use crate::browsers::BrowsersPanel;
use crate::layout::{GAP_SECTION, PAGE_PADDING};
use crate::sync::SyncPanel;

/// A section of the Settings page, with what it shows as it was read.
#[derive(Clone, PartialEq)]
pub enum Section {
    Sync(Box<SyncState>),
    /// The launch settings, as saved.
    Browsers(LaunchSettings),
    About,
}

impl Section {
    pub fn kind(&self) -> SectionKind {
        match self {
            Self::Sync(_) => SectionKind::Sync,
            Self::Browsers(_) => SectionKind::Browsers,
            Self::About => SectionKind::About,
        }
    }
}

/// Which section, without its data: what a section button asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SectionKind {
    Sync,
    Browsers,
    About,
}

impl SectionKind {
    const ALL: [Self; 3] = [Self::Sync, Self::Browsers, Self::About];

    fn title(self) -> &'static str {
        match self {
            Self::Sync => "Sync",
            Self::Browsers => "Browsers",
            Self::About => "About",
        }
    }
}

#[derive(PartialEq)]
pub struct SettingsPage {
    section: Section,
    installed: Vec<BrowserKind>,
    on_section: EventHandler<SectionKind>,
    on_close: EventHandler<()>,
}

impl SettingsPage {
    /// Shows `section`; the Browsers one lists the supported browsers
    /// `installed`. `on_section` runs when another section is picked,
    /// `on_close` when the Close button is pressed.
    pub fn new(
        section: Section,
        installed: Vec<BrowserKind>,
        on_section: EventHandler<SectionKind>,
        on_close: EventHandler<()>,
    ) -> Self {
        Self {
            section,
            installed,
            on_section,
            on_close,
        }
    }
}

impl Component for SettingsPage {
    fn render(&self) -> impl IntoElement {
        let shown = self.section.kind();
        let segments = SectionKind::ALL.into_iter().map(|kind| {
            let on_section = self.on_section.clone();
            ButtonSegment::new()
                .key(kind.title())
                .selected(kind == shown)
                .on_press(move |_: Event<PressEventData>| {
                    if kind != shown {
                        on_section.call(kind);
                    }
                })
                .child(kind.title())
        });
        let body = match self.section.clone() {
            Section::Sync(state) => SyncPanel::new(*state).into_element(),
            Section::Browsers(settings) => {
                BrowsersPanel::new(settings, self.installed.clone()).into_element()
            }
            Section::About => AboutPanel::new().into_element(),
        };

        rect()
            .expanded()
            .content(Content::Flex)
            .child(
                rect()
                    .width(Size::fill())
                    .padding((PAGE_PADDING, PAGE_PADDING, 0., PAGE_PADDING))
                    .spacing(GAP_SECTION)
                    .child(
                        rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .child(label().width(Size::flex(1.)).title().text("Settings"))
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
                    .child(SegmentedButton::new().children(segments)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(body),
            )
    }
}
