//! Command lines per browser family.

use quiver_core::BrowserKind;
use url::Url;

use crate::resolve::DetectedBrowser;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Spawn this program with these arguments, detached.
    Run(Vec<String>),
    /// Wait until the window opened by the previous step is ready.
    WaitForNewWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
}

/// What a Zen plan needs to know about the Zen it opens the set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZenState {
    /// A Zen window is already open.
    pub window_open: bool,
    /// Zen puts new tabs first (`zen.view.show-newtab-button-top`, on by
    /// default) rather than last.
    pub new_tabs_first: bool,
}

impl Default for ZenState {
    fn default() -> Self {
        Self {
            window_open: false,
            new_tabs_first: true,
        }
    }
}

/// Builds the steps that open `urls`, in order, in one new window.
/// `zen` is only read for Zen.
pub fn plan(
    browser: &DetectedBrowser,
    profile: Option<&str>,
    urls: &[Url],
    zen: ZenState,
) -> Result<Plan> {
    if urls.is_empty() {
        return Err(Error::EmptySet);
    }
    let urls: Vec<String> = urls.iter().map(|u| u.as_str().to_owned()).collect();
    let with = |flags: &[String], rest: &[String]| -> Step {
        Step::Run(
            browser
                .command
                .iter()
                .chain(flags)
                .chain(rest)
                .cloned()
                .collect(),
        )
    };
    let mozilla_profile: Vec<String> = profile
        .map(|p| vec!["-P".to_owned(), p.to_owned()])
        .unwrap_or_default();

    let steps = match &browser.kind {
        BrowserKind::Brave => {
            let mut flags: Vec<String> = profile
                .map(|p| format!("--profile-directory={p}"))
                .into_iter()
                .collect();
            flags.push("--new-window".into());
            vec![with(&flags, &urls)]
        }
        // Firefox's `--new-window` takes one URL and appends each
        // `--new-tab`, so: open the first URL in a new window, wait, then
        // add the others in order (docs/spikes/browser-cli.md).
        BrowserKind::Firefox => {
            let (first, rest) = urls.split_first().expect("urls is not empty");
            let mut new_window = mozilla_profile.clone();
            new_window.push("--new-window".into());
            let mut steps = vec![with(&new_window, std::slice::from_ref(first))];
            if !rest.is_empty() {
                steps.push(Step::WaitForNewWindow);
                let mut new_tab = mozilla_profile;
                new_tab.push("--new-tab".into());
                steps.extend(
                    rest.iter()
                        .map(|url| with(&new_tab, std::slice::from_ref(url))),
                );
            }
            steps
        }
        // Zen ignores extra URLs after `--new-window` and, by default, puts
        // each new tab first, so: open the last URL in a new window, wait,
        // then add the others last-to-first. With new tabs last, it goes
        // first-to-last like Firefox (docs/spikes/browser-cli.md). Zen's window
        // sync copies the open windows' tabs into a new window, but leaves
        // a `--blank-window` one alone. Zen does not save a `--blank-window`
        // window that starts Zen, so that flag waits for an open window.
        // Zen can send a `--new-tab` URL to Little Zen, a pop-up window, but
        // not a `--data` one, so each other tab opens as a page that loads
        // its URL.
        BrowserKind::Zen => {
            let (first, rest): (&String, Vec<&String>) = if zen.new_tabs_first {
                let (last, rest) = urls.split_last().expect("urls is not empty");
                (last, rest.iter().rev().collect())
            } else {
                let (first, rest) = urls.split_first().expect("urls is not empty");
                (first, rest.iter().collect())
            };
            let mut new_window = mozilla_profile.clone();
            new_window.push(
                if zen.window_open {
                    "--blank-window"
                } else {
                    "--new-window"
                }
                .into(),
            );
            let mut steps = vec![with(&new_window, std::slice::from_ref(first))];
            if !rest.is_empty() {
                steps.push(Step::WaitForNewWindow);
                let mut data = mozilla_profile;
                data.push("--data".into());
                steps.extend(
                    rest.into_iter()
                        .map(|url| with(&data, &[redirect_page(url)])),
                );
            }
            steps
        }
        BrowserKind::Other(_) => urls
            .iter()
            .map(|url| Step::Run(vec!["xdg-open".into(), url.clone()]))
            .collect(),
    };
    Ok(Plan { steps })
}

/// A `data:` page that replaces itself with `url`, so the page leaves no
/// entry in the tab's history. If its script does not run, a refresh a
/// second later sends the tab on, and failing that, a link does.
fn redirect_page(url: &str) -> String {
    // Escaping `<` keeps a `</script>` in the URL from ending the script.
    let target = serde_json::to_string(url)
        .expect("a string always serializes")
        .replace('<', "\\u003c");
    let attr = url
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!doctype html><meta http-equiv=\"refresh\" content=\"1;url={attr}\">\
         <script>location.replace({target})</script><a href=\"{attr}\">{attr}</a>"
    );
    let mut page = String::from("data:text/html;charset=utf-8,");
    for byte in html.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            page.push(char::from(byte));
        } else {
            page.push_str(&format!("%{byte:02X}"));
        }
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(page: &str) -> String {
        let encoded = page.strip_prefix("data:text/html;charset=utf-8,").unwrap();
        let mut bytes = Vec::new();
        let mut rest = encoded.as_bytes();
        while let [first, tail @ ..] = rest {
            assert!(
                first.is_ascii_alphanumeric() || b"-._~%".contains(first),
                "{encoded}"
            );
            if *first == b'%' {
                let hex = std::str::from_utf8(&tail[..2]).unwrap();
                bytes.push(u8::from_str_radix(hex, 16).unwrap());
                rest = &tail[2..];
            } else {
                bytes.push(*first);
                rest = tail;
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_redirect_page_replaces_itself_with_the_url() {
        let page = decode(&redirect_page("https://a.example/it's?q=1#top"));

        assert!(
            page.contains(r#"<script>location.replace("https://a.example/it's?q=1#top")</script>"#),
            "{page}"
        );
    }

    /// The tab still gets to its URL when the script does not run: by a
    /// refresh a second later, or by a link to click.
    #[test]
    fn a_redirect_page_falls_back_to_a_refresh_and_a_link() {
        let page = decode(&redirect_page("https://a.example/?a=1&b=\"2\""));

        assert!(
            page.contains(
                r#"<meta http-equiv="refresh" content="1;url=https://a.example/?a=1&amp;b=&quot;2&quot;">"#
            ),
            "{page}"
        );
        assert!(
            page.contains(
                r#"<a href="https://a.example/?a=1&amp;b=&quot;2&quot;">https://a.example/?a=1&amp;b=&quot;2&quot;</a>"#
            ),
            "{page}"
        );
    }

    #[test]
    fn a_script_tag_in_the_url_cannot_end_the_redirect_script() {
        let page = decode(&redirect_page("https://a.example/#</script><b>"));

        assert!(
            page.contains(
                r#"<script>location.replace("https://a.example/#\u003c/script>\u003cb>")</script>"#
            ),
            "{page}"
        );
        assert!(!page.contains("<b>"), "{page}");
    }
}
