//! Settings → Sync: turn sync on, point Quiver at the user's own relay and,
//! optionally, change queue, keep their token in the system keyring and test
//! the connection.
//!
//! Only "Test connection" touches the network, and only when pressed.

use std::rc::Rc;

use freya::prelude::*;
use quiver_core::SyncSettings;
use url::Url;

use crate::backend::{Backend, KeyringToken, SyncState};
use crate::devices::DevicesSection;
use crate::layout::{GAP, GAP_SECTION, GAP_SMALL, PAGE_PADDING, PANEL_PADDING, field_row};

/// The last thing the panel did, shown under the buttons.
#[derive(Clone, PartialEq)]
enum Feedback {
    Testing,
    Info(String),
    Error(String),
}

/// Where the relay token stands. Quiver asks for it once, then keeps it in
/// the keyring until it is changed or removed.
#[derive(Clone, PartialEq)]
enum TokenStep {
    /// No keyring, so there is nowhere safe to keep a token: sync is disabled.
    NoKeyring(String),
    /// No token yet: ask for one.
    Ask,
    /// A token is in the keyring.
    Saved,
    /// Replacing the token in the keyring.
    Change,
}

impl TokenStep {
    fn of(token: &KeyringToken) -> Self {
        match token {
            KeyringToken::Unavailable(why) => Self::NoKeyring(why.clone()),
            KeyringToken::Missing => Self::Ask,
            KeyringToken::Saved => Self::Saved,
        }
    }

    /// Whether the token field is shown.
    fn asks(&self) -> bool {
        matches!(self, Self::Ask | Self::Change)
    }
}

#[derive(PartialEq)]
pub struct SyncPanel {
    state: SyncState,
    key: DiffKey,
}

impl SyncPanel {
    /// The sync settings and the token as `state` holds them.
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
        let queue = use_state(|| {
            self.state
                .settings
                .queue
                .as_ref()
                .map(Url::to_string)
                .unwrap_or_default()
        });
        let mut token = use_state(String::new);
        let mut step = use_state(|| TokenStep::of(&self.state.token));
        let mut feedback = use_state(|| None::<Feedback>);
        let mut confirming_removal = use_state(|| false);
        // Devices pair through the running sync, so they wait for "on" to be saved.
        let mut saved_on = use_state(|| self.state.settings.enabled);

        // The token typed in the field, or `None` to keep the saved one.
        let typed_token = move || {
            let typed = token.peek().trim().to_owned();
            (step.peek().asks() && !typed.is_empty()).then_some(typed)
        };

        let mut save = {
            let backend = backend.clone();
            move || {
                let urls = parse_url(&relay.peek(), "relay")
                    .and_then(|relay| Ok((relay, parse_url(&queue.peek(), "queue")?)));
                let (relay, queue) = match urls {
                    Ok(urls) => urls,
                    Err(e) => return feedback.set(Some(Feedback::Error(e))),
                };
                let settings = SyncSettings {
                    enabled: *enabled.peek(),
                    relay,
                    queue,
                };
                let new_token = typed_token();
                match backend.save_sync(&settings, new_token.as_deref()) {
                    Ok(()) => {
                        saved_on.set(settings.enabled);
                        if new_token.is_some() {
                            token.set(String::new());
                            step.set(TokenStep::Saved);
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
        let on_relay_submit = {
            let mut save = save.clone();
            move |_: String| save()
        };
        let on_queue_submit = move |_: String| save();
        let on_change_token = move |_: Event<PressEventData>| step.set(TokenStep::Change);
        let on_keep_token = move |_: Event<PressEventData>| {
            token.set(String::new());
            step.set(TokenStep::Saved);
        };
        let on_remove_token = move |_: Event<PressEventData>| confirming_removal.set(true);
        let on_keep_saved_token = move |_: Event<PressEventData>| confirming_removal.set(false);
        let on_confirm_remove = {
            let backend = backend.clone();
            move |_: Event<PressEventData>| match backend.forget_token() {
                Ok(()) => {
                    confirming_removal.set(false);
                    step.set(TokenStep::Ask);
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
            let url = match parse_url(&relay.peek(), "relay") {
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
        let caption = |text: &str| {
            label()
                .caption()
                .color(colors.text_secondary)
                .text(text.to_owned())
        };
        let shown_step = step.read().clone();
        let no_keyring = match &shown_step {
            TokenStep::NoKeyring(why) => Some(why.clone()),
            _ => None,
        };
        let keyring_ok = no_keyring.is_none();
        let on = *enabled.read() && keyring_ok;
        let changing = shown_step == TokenStep::Change;
        let explainer = if on {
            "Quiver syncs only through the relay and queue below. Without a relay, devices sync only on the same network."
        } else {
            "Sync is off. Quiver makes no network connections."
        };
        let token_row = match shown_step {
            TokenStep::Ask | TokenStep::Change => rect()
                .spacing(GAP_SMALL)
                .child(field_row(
                    "Token",
                    colors.text_secondary,
                    Input::new(token)
                        .mode(InputMode::Hidden('•'))
                        .placeholder("Relay token")
                        .width(Size::fill())
                        .on_pre_key_down(crate::shortcuts::field_keys),
                ))
                .child(
                    rect()
                        .horizontal()
                        .cross_align(Alignment::Center)
                        .spacing(GAP)
                        .child(caption(
                            "Quiver asks for it once and keeps it in the system keyring.",
                        ))
                        .maybe(changing, |el| {
                            el.child(
                                Button::new()
                                    .compact()
                                    .flat()
                                    .on_press(on_keep_token)
                                    .child("Keep current token"),
                            )
                        }),
                )
                .into_element(),
            TokenStep::Saved if *confirming_removal.read() => rect()
                .horizontal()
                .cross_align(Alignment::Center)
                .spacing(GAP)
                .child(
                    label()
                        .color(colors.error)
                        .text("Remove the token? Sync stops until you enter it again."),
                )
                .child(
                    Button::new()
                        .compact()
                        .filled()
                        .on_press(on_confirm_remove)
                        .child("Confirm remove"),
                )
                .child(
                    Button::new()
                        .compact()
                        .outline()
                        .on_press(on_keep_saved_token)
                        .child("Keep"),
                )
                .into_element(),
            TokenStep::Saved => rect()
                .horizontal()
                .cross_align(Alignment::Center)
                .spacing(GAP)
                .child(caption("A token is saved in the system keyring."))
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_change_token)
                        .child("Change token"),
                )
                .child(
                    Button::new()
                        .compact()
                        .flat()
                        .on_press(on_remove_token)
                        .child("Remove token"),
                )
                .into_element(),
            TokenStep::NoKeyring(_) => rect().into_element(),
        };
        let devices_shown = *saved_on.read() && keyring_ok;
        let testing = matches!(*feedback.read(), Some(Feedback::Testing));
        let feedback_line = feedback.read().clone().map(|feedback| match feedback {
            Feedback::Testing => label()
                .color(colors.text_secondary)
                .text("Connecting to the relay…"),
            Feedback::Info(text) => label().color(colors.text_secondary).text(text),
            Feedback::Error(text) => label().color(colors.error).text(text),
        });

        let body = rect()
            .width(Size::fill())
            .padding(PAGE_PADDING)
            .spacing(GAP_SECTION)
            .map(no_keyring, |el, why| {
                el.child(keyring_warning(&why, colors.warning, colors.text_secondary))
            })
            .child(
                rect()
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(GAP)
                    .child(Switch::new(enabled).enabled(keyring_ok))
                    .child("Sync with my other devices"),
            )
            .child(caption(explainer))
            .maybe(on, |el| {
                el.child(field_row(
                    "Relay",
                    colors.text_secondary,
                    Input::new(relay)
                        .placeholder("https://relay.example.com")
                        .width(Size::fill())
                        .on_pre_key_down(crate::shortcuts::field_keys)
                        .on_submit(on_relay_submit),
                ))
                .child(token_row)
                .child(field_row(
                    "Queue",
                    colors.text_secondary,
                    Input::new(queue)
                        .placeholder("https://queue.example.com (optional)")
                        .width(Size::fill())
                        .on_pre_key_down(crate::shortcuts::field_keys)
                        .on_submit(on_queue_submit),
                ))
                .child(caption(
                    "Devices that are not on at the same time sync through the change queue. \
                     It keeps only sealed changes and uses the relay token.",
                ))
            })
            .maybe(keyring_ok, |el| {
                el.child(
                    rect()
                        .horizontal()
                        .spacing(GAP)
                        .child(Button::new().filled().on_press(on_save).child("Save"))
                        .maybe(on, |el| {
                            el.child(
                                Button::new()
                                    .outline()
                                    .enabled(!testing)
                                    .on_press(on_test)
                                    .child("Test connection"),
                            )
                        }),
                )
            })
            .maybe_child(feedback_line)
            .maybe(devices_shown, |el| el.child(DevicesSection::new()));

        // Scrolls once the device list outgrows the window.
        ScrollView::new().expanded().child(body)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Why sync is disabled when there is no system keyring.
fn keyring_warning(why: &str, accent: Color, text: Color) -> impl IntoElement {
    rect()
        .width(Size::fill())
        .padding(PANEL_PADDING)
        .spacing(GAP_SMALL)
        .corner_radius(8.)
        .border(Border::new().fill(accent).width(1.))
        .child(label().color(accent).text("No system keyring"))
        .child(label().caption().color(text).text(format!(
            "Sync needs the system keyring to keep the relay token safe ({why}). \
             Install or unlock a keyring, such as GNOME Keyring or KWallet, then open this screen again."
        )))
}

/// A server URL as typed: empty means none; a bare host means https. `what`
/// names the server in errors.
fn parse_url(raw: &str, what: &str) -> Result<Option<Url>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let full = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = Url::parse(&full).map_err(|e| format!("invalid {what} URL: {e}"))?;
    match url.scheme() {
        "http" | "https" => Ok(Some(url)),
        _ => Err(format!("{what} URL must start with http:// or https://")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_host_means_https() {
        let url = parse_url(" relay.example.com ", "relay").unwrap().unwrap();
        assert_eq!(url.as_str(), "https://relay.example.com/");
    }

    #[test]
    fn empty_means_no_relay() {
        assert_eq!(parse_url("  ", "relay"), Ok(None));
    }

    #[test]
    fn plain_http_is_allowed_for_a_local_relay() {
        let url = parse_url("http://192.168.1.5:3340", "relay")
            .unwrap()
            .unwrap();
        assert_eq!(url.as_str(), "http://192.168.1.5:3340/");
    }

    #[test]
    fn other_schemes_and_garbage_are_refused() {
        assert_eq!(
            parse_url("ftp://relay.example.com", "relay"),
            Err("relay URL must start with http:// or https://".into())
        );
        assert!(
            parse_url("https://", "relay")
                .unwrap_err()
                .starts_with("invalid relay URL")
        );
    }
}
