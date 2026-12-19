//! Settings → Sync: turn sync on, point Quiver at the user's own relay, keep
//! its token in the system keyring and test the connection.
//!
//! Only "Test connection" touches the network, and only when pressed.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::SyncSettings;
use url::Url;

use crate::backend::{Backend, KeyringToken, SyncState};

/// Width of the captions on the left of the field rows.
const LABEL_WIDTH: f32 = 64.;

/// The last thing the panel did, shown under the buttons.
#[derive(Clone, PartialEq)]
enum Feedback {
    Testing,
    Info(String),
    Error(String),
}

#[derive(PartialEq)]
pub struct SyncPanel {
    state: SyncState,
    key: DiffKey,
}

impl SyncPanel {
    pub fn new(state: SyncState) -> Self {
        Self {
            state,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for SyncPanel {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SyncPanel {
    fn render(&self) -> impl IntoElement {
        let backend = use_consume::<Rc<dyn Backend>>();
        let theme = use_theme();
        let enabled = use_state(|| self.state.settings.enabled);
        let relay = use_state(|| {
            self.state
                .settings
                .relay
                .as_ref()
                .map(Url::to_string)
                .unwrap_or_default()
        });
        let mut token = use_state(String::new);
        let mut saved_token = use_state(|| self.state.token.clone());
        let mut feedback = use_state(|| None::<Feedback>);

        // What the user typed, or `None` to keep the saved token.
        let typed_token = move || Some(token.peek().trim().to_owned()).filter(|t| !t.is_empty());

        let mut save = {
            let backend = backend.clone();
            move || {
                let relay = match parse_relay(&relay.peek()) {
                    Ok(relay) => relay,
                    Err(e) => return feedback.set(Some(Feedback::Error(e))),
                };
                let settings = SyncSettings {
                    enabled: *enabled.peek(),
                    relay,
                };
                let new_token = typed_token();
                match backend.save_sync(&settings, new_token.as_deref()) {
                    Ok(()) => {
                        if new_token.is_some() {
                            token.set(String::new());
                            saved_token.set(KeyringToken::Saved);
                        }
                        feedback.set(Some(Feedback::Info("Saved sync settings".into())));
                    }
                    Err(e) => feedback.set(Some(Feedback::Error(format!("Could not save: {e}")))),
                }
            }
        };
        let on_save = {
            let mut save = save.clone();
            move |_: Event<PressEventData>| save()
        };
        let on_relay_submit = move |_: String| save();
        let on_forget = {
            let backend = backend.clone();
            move |_: Event<PressEventData>| match backend.forget_token() {
                Ok(()) => {
                    saved_token.set(KeyringToken::Missing);
                    feedback.set(Some(Feedback::Info(
                        "Removed the token from the keyring".into(),
                    )));
                }
                Err(e) => feedback.set(Some(Feedback::Error(format!(
                    "Could not remove the token: {e}"
                )))),
            }
        };
        let on_test = move |_: Event<PressEventData>| {
            let url = match parse_relay(&relay.peek()) {
                Ok(Some(url)) => url,
                Ok(None) => {
                    return feedback.set(Some(Feedback::Error("Enter a relay URL to test".into())));
                }
                Err(e) => return feedback.set(Some(Feedback::Error(e))),
            };
            let host = url.host_str().unwrap_or_default().to_owned();
            let testing = backend.test_relay(url, typed_token());
            feedback.set(Some(Feedback::Testing));
            spawn(async move {
                let result = match testing.await {
                    Ok(took) => {
                        Feedback::Info(format!("Connected to {host} in {} ms", took.as_millis()))
                    }
                    Err(e) => Feedback::Error(e),
                };
                feedback.set(Some(result));
            });
        };

        let colors = theme.read().colors.clone();
        let caption =
            |text: &str, color: Color| label().caption().color(color).text(text.to_owned());
        let explainer = if *enabled.read() {
            "Quiver syncs only through the relay below. Without a relay, devices sync only on the same network."
        } else {
            "Sync is off. Quiver makes no network connections."
        };
        let token_note = match &*saved_token.read() {
            KeyringToken::Saved => rect()
                .horizontal()
                .cross_align(Alignment::Center)
                .spacing(8.)
                .child(caption(
                    "A token is saved in the system keyring.",
                    colors.text_secondary,
                ))
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_forget)
                        .child("Forget token"),
                )
                .into_element(),
            KeyringToken::Missing => caption(
                "The token goes in the system keyring, never in Quiver's database.",
                colors.text_secondary,
            )
            .into_element(),
            KeyringToken::Unavailable(why) => caption(
                &format!("No system keyring ({why}), so a token cannot be saved."),
                colors.error,
            )
            .into_element(),
        };
        let testing = matches!(*feedback.read(), Some(Feedback::Testing));
        let feedback_line = feedback.read().clone().map(|feedback| match feedback {
            Feedback::Testing => label()
                .color(colors.text_secondary)
                .text("Connecting to the relay…"),
            Feedback::Info(text) => label().color(colors.text_secondary).text(text),
            Feedback::Error(text) => label().color(colors.error).text(text),
        });

        rect()
            .expanded()
            .padding(16.)
            .spacing(12.)
            .child(label().title().text("Sync"))
            .child(
                rect()
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(8.)
                    .child(Switch::new(enabled))
                    .child("Sync with my other devices"),
            )
            .child(caption(explainer, colors.text_secondary))
            .child(field_row(
                "Relay",
                colors.text_secondary,
                Input::new(relay)
                    .placeholder("https://relay.example.com")
                    .width(Size::fill())
                    .on_submit(on_relay_submit),
            ))
            .child(field_row(
                "Token",
                colors.text_secondary,
                Input::new(token)
                    .mode(InputMode::Hidden('•'))
                    .placeholder("Relay token (optional)")
                    .width(Size::fill()),
            ))
            .child(token_note)
            .child(
                rect()
                    .horizontal()
                    .spacing(8.)
                    .child(Button::new().filled().on_press(on_save).child("Save"))
                    .child(
                        Button::new()
                            .outline()
                            .enabled(!testing)
                            .on_press(on_test)
                            .child("Test connection"),
                    ),
            )
            .maybe_child(feedback_line)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn field_row(text: &str, color: Color, field: impl IntoElement) -> impl IntoElement {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .spacing(8.)
        .child(
            label()
                .width(Size::px(LABEL_WIDTH))
                .color(color)
                .caption()
                .text(text.to_owned()),
        )
        .child(rect().width(Size::flex(1.)).child(field))
}

/// The relay URL as typed: empty means no relay; a bare host means https.
fn parse_relay(raw: &str) -> Result<Option<Url>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let full = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = Url::parse(&full).map_err(|e| format!("invalid relay URL: {e}"))?;
    match url.scheme() {
        "http" | "https" => Ok(Some(url)),
        _ => Err("relay URL must start with http:// or https://".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_host_means_https() {
        let url = parse_relay(" relay.example.com ").unwrap().unwrap();
        assert_eq!(url.as_str(), "https://relay.example.com/");
    }

    #[test]
    fn empty_means_no_relay() {
        assert_eq!(parse_relay("  "), Ok(None));
    }

    #[test]
    fn plain_http_is_allowed_for_a_local_relay() {
        let url = parse_relay("http://192.168.1.5:3340").unwrap().unwrap();
        assert_eq!(url.as_str(), "http://192.168.1.5:3340/");
    }

    #[test]
    fn other_schemes_and_garbage_are_refused() {
        assert_eq!(
            parse_relay("ftp://relay.example.com"),
            Err("relay URL must start with http:// or https://".into())
        );
        assert!(
            parse_relay("https://")
                .unwrap_err()
                .starts_with("invalid relay URL")
        );
    }
}
