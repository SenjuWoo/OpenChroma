//! Community library (ADR-022): opt-in, studio only, a static index of effect files.
//!
//! While `community_enabled` is off, nothing here touches the transport. With it on,
//! requests happen only on a user action: opening the Community tab (once per session
//! and address), Refresh and Get. Requests run on a worker thread; the UI is woken when
//! one finishes. A download enters the local library only after its size, SHA-256 and
//! full effect validation pass. Submitting only opens the browser.

pub mod http;
pub mod index;
mod view;

use crate::library::{self, EffectFile};
use chroma_core::AppSettings;
use http::{Fetch, Transport};
use index::{Index, Location};
use std::sync::{
    Arc,
    mpsc::{Receiver, Sender, channel},
};

pub const INDEX_CAP: usize = index::MAX_INDEX_BYTES;
pub const EFFECT_CAP: usize = library::MAX_FILE_BYTES;
/// Longest browser address the submit flow builds (GitHub answers 414 above about 8 KiB).
pub const MAX_SUBMIT_URL: usize = 6000;

/// A finished request.
pub enum Reply {
    Index {
        key: String,
        result: Result<(Location, Index), String>,
    },
    Effect(Result<EffectFile, String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Busy {
    Index,
    Get(String),
}

/// Community tab state, owned by the library drawer.
pub struct Community {
    fetch: Arc<dyn Fetch>,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    /// The list and where it came from.
    pub listing: Option<(Location, Index)>,
    /// The Settings address the list (or the last attempt) belongs to.
    key: Option<String>,
    pub error: Option<String>,
    pub busy: Option<Busy>,
    /// Library item picked for "Submit to the community".
    pub pick: usize,
    /// Demo only: Get this id once the list is loaded.
    pub auto_get: Option<String>,
}

impl Default for Community {
    fn default() -> Self {
        Community::with_fetch(Arc::new(Transport))
    }
}

fn key_of(app: &AppSettings) -> String {
    app.community_index.trim().to_string()
}

impl Community {
    pub fn with_fetch(fetch: Arc<dyn Fetch>) -> Community {
        let (tx, rx) = channel();
        Community {
            fetch,
            tx,
            rx,
            listing: None,
            key: None,
            error: None,
            busy: None,
            pick: 0,
            auto_get: None,
        }
    }

    /// The Community tab was shown: loads the list the first time per session, and again
    /// only if the address in Settings changed.
    pub fn open(&mut self, app: &AppSettings, wake: impl FnOnce() + Send + 'static) {
        if !app.community_enabled || self.busy.is_some() {
            return;
        }
        if self.key.as_deref() == Some(key_of(app).as_str()) {
            return;
        }
        self.refresh(app, wake);
    }

    /// Loads the list. Returns whether a request was started.
    pub fn refresh(&mut self, app: &AppSettings, wake: impl FnOnce() + Send + 'static) -> bool {
        if !app.community_enabled || self.busy.is_some() {
            return false;
        }
        let key = key_of(app);
        self.key = Some(key.clone());
        let loc = match Location::from_setting(&app.community_index) {
            Ok(loc) => loc,
            Err(e) => {
                self.listing = None;
                self.error = Some(e);
                return false;
            }
        };
        self.error = None;
        self.busy = Some(Busy::Index);
        let fetch = self.fetch.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = fetch
                .get(&loc.index_target(), INDEX_CAP)
                .and_then(|bytes| index::parse(&bytes))
                .map(|index| (loc, index));
            let _ = tx.send(Reply::Index { key, result });
            wake();
        });
        true
    }

    /// Downloads and verifies one listed effect. Returns whether a request was started.
    pub fn get(
        &mut self,
        app: &AppSettings,
        id: &str,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        if !app.community_enabled || self.busy.is_some() {
            return false;
        }
        let Some((loc, index)) = &self.listing else {
            return false;
        };
        let Some(item) = index.items.iter().find(|i| i.id == id).cloned() else {
            return false;
        };
        if !item.readable() {
            self.error = Some(format!("\"{}\" needs a newer OpenChroma", item.name));
            return false;
        }
        let target = match loc.resolve(&item.path) {
            Ok(t) => t,
            Err(e) => {
                self.error = Some(e);
                return false;
            }
        };
        self.error = None;
        self.busy = Some(Busy::Get(item.id.clone()));
        let fetch = self.fetch.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = fetch
                .get(&target, EFFECT_CAP)
                .and_then(|bytes| index::verify(&item, &bytes));
            let _ = tx.send(Reply::Effect(result));
            wake();
        });
        true
    }

    /// Applies finished requests. Downloads are handed back for the caller to store.
    /// Results that arrive after the switch was turned off are dropped.
    pub fn poll(&mut self, app: &AppSettings) -> Vec<Result<EffectFile, String>> {
        let mut out = Vec::new();
        while let Ok(reply) = self.rx.try_recv() {
            self.busy = None;
            if !app.community_enabled {
                continue;
            }
            match reply {
                Reply::Index { key, result } => {
                    if Some(&key) != self.key.as_ref() {
                        continue;
                    }
                    match result {
                        Ok(listing) => {
                            let names = listing.1.items.len();
                            self.pick = self.pick.min(names);
                            self.listing = Some(listing);
                            self.error = None;
                        }
                        Err(e) => {
                            self.listing = None;
                            self.error = Some(if key.is_empty() && e.contains("404") {
                                "The official library isn't online yet. You can use another library address in Settings.".into()
                            } else {
                                e
                            });
                        }
                    }
                }
                Reply::Effect(result) => {
                    if let Err(e) = &result {
                        self.error = Some(e.clone());
                    }
                    out.push(result);
                }
            }
        }
        out
    }

    pub fn submit_url(&self) -> Option<&str> {
        self.listing
            .as_ref()
            .and_then(|(_, index)| index.submit_url.as_deref())
    }
}

/// What "Submit to the community" does.
#[derive(Clone, Debug, PartialEq)]
pub enum Submit {
    /// Open this address; the share code is in the body.
    Open(String),
    /// Too long for an address: put `code` on the clipboard, then open `url`, whose body
    /// asks the user to paste it.
    Paste { url: String, code: String },
}

/// Percent-encoding for query values: unreserved characters stay, everything else is
/// `%XX` of its UTF-8 bytes.
pub fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The browser address for submitting `file` to the library whose index names
/// `submit_url`. Only `https://` pages are accepted; the address never exceeds 6,000
/// characters.
pub fn submit_link(submit_url: &str, file: &EffectFile, code: &str) -> Result<Submit, String> {
    let page = index::valid_submit_url(submit_url)
        .ok_or("This library's submission page is not a secure https:// address")?;
    let join = if page.contains('?') { '&' } else { '?' };
    let title = format!("Effect: {}", file.name);
    let mut about = String::new();
    if !file.author.is_empty() {
        about.push_str(&format!("Author: {}\n", file.author));
    }
    if !file.description.is_empty() {
        about.push_str(&format!("Description: {}\n", file.description));
    }
    if !file.tags.is_empty() {
        about.push_str(&format!("Tags: {}\n", file.tags.join(", ")));
    }
    let footer = format!("\nShared from OpenChroma {}.", env!("CARGO_PKG_VERSION"));
    let link = |body: &str| {
        format!(
            "{page}{join}title={}&body={}",
            encode_query(&title),
            encode_query(body)
        )
    };
    let full = link(&format!(
        "Name: {}\n{about}\nShare code:\n\n```\n{code}\n```\n{footer}",
        file.name
    ));
    if full.len() <= MAX_SUBMIT_URL {
        return Ok(Submit::Open(full));
    }
    let short = link(&format!(
        "Name: {}\n{about}\nShare code: OpenChroma copied it to your clipboard. Paste it below (it starts with OC1-).\n\n\n{footer}",
        file.name
    ));
    if short.len() <= MAX_SUBMIT_URL {
        return Ok(Submit::Paste {
            url: short,
            code: code.to_string(),
        });
    }
    Err("The submission page address is too long".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Defaults, share_code};
    use chroma_core::{Effect, effect::builtin};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    /// Counts calls and answers from the fixture folder, never the network.
    struct Counting {
        calls: AtomicUsize,
    }

    impl Fetch for Counting {
        fn get(&self, target: &str, cap: usize) -> Result<Vec<u8>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            http::Folder.get(target, cap)
        }
    }

    fn wait(c: &mut Community, app: &AppSettings) -> Vec<Result<EffectFile, String>> {
        for _ in 0..500 {
            if c.busy.is_none() {
                return Vec::new();
            }
            let out = c.poll(app);
            if c.busy.is_none() {
                return out;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the worker did not finish");
    }

    #[test]
    fn disabled_makes_no_request() {
        let counter = Arc::new(Counting {
            calls: AtomicUsize::new(0),
        });
        let mut c = Community::with_fetch(counter.clone());
        let fixture = index::tests::fixture_dir();
        let mut app = AppSettings {
            community_enabled: false,
            community_index: fixture.display().to_string(),
            ..AppSettings::default()
        };
        // Every entry point, repeatedly, with the switch off.
        for _ in 0..3 {
            c.open(&app, || {});
            assert!(!c.refresh(&app, || {}));
            assert!(!c.get(&app, "aurora-veil", || {}));
            assert!(c.poll(&app).is_empty());
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(counter.calls.load(Ordering::SeqCst), 0);
        assert!(c.busy.is_none() && c.listing.is_none());
        // Also with the default (online) address: still nothing.
        app.community_index.clear();
        c.open(&app, || {});
        assert_eq!(counter.calls.load(Ordering::SeqCst), 0);

        // The counter does see requests once the user opts in.
        app.community_index = fixture.display().to_string();
        app.community_enabled = true;
        c.open(&app, || {});
        wait(&mut c, &app);
        assert_eq!(counter.calls.load(Ordering::SeqCst), 1);
        assert_eq!(c.listing.as_ref().unwrap().1.items.len(), 3);
        // Opening the tab again in the same session does not fetch again.
        c.open(&app, || {});
        assert!(c.busy.is_none());
        assert_eq!(counter.calls.load(Ordering::SeqCst), 1);
        let id = c.listing.as_ref().unwrap().1.items[0].id.clone();
        assert!(c.get(&app, &id, || {}));
        let got = wait(&mut c, &app);
        assert_eq!(counter.calls.load(Ordering::SeqCst), 2);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].as_ref().unwrap().id, id);
        // Turned off again: no more requests, and late answers are dropped.
        app.community_enabled = false;
        assert!(!c.refresh(&app, || {}));
        assert!(!c.get(&app, &id, || {}));
        assert_eq!(counter.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn submit_url_is_https_and_capped() {
        let mut file = library::EffectFile::new(
            "Night sky & more",
            builtin(Effect::Starlight).unwrap(),
            Defaults::default(),
        );
        file.author = "Someone".into();
        let code = share_code(&file).unwrap();
        let page = "https://github.com/example/library/issues/new";
        for bad in [
            "http://github.com/example/library/issues/new",
            "javascript:alert(1)",
            "file:///C:/x.html",
            "ftp://example.com/",
            "https://user:pw@github.com/x",
            "https://github.com/x#frag",
            "https://github.com/a b",
            "",
        ] {
            assert!(submit_link(bad, &file, &code).is_err(), "{bad}");
        }
        let Submit::Open(url) = submit_link(page, &file, &code).unwrap() else {
            panic!("a short code fits in the address");
        };
        assert!(url.starts_with(&format!(
            "{page}?title=Effect%3A%20Night%20sky%20%26%20more&body="
        )));
        assert!(url.contains(&encode_query(&code)));
        assert!(url.len() <= MAX_SUBMIT_URL);
        assert!(!url.contains(' ') && !url.contains('\n'));
        // A page with its own query gets the fields appended.
        let Submit::Open(url) =
            submit_link(&format!("{page}?template=effect.md"), &file, &code).unwrap()
        else {
            panic!();
        };
        assert!(url.starts_with(&format!("{page}?template=effect.md&title=")));
        // A code too long for an address goes to the clipboard instead.
        let long = format!("OC1-{}", "A".repeat(7000));
        match submit_link(page, &file, &long).unwrap() {
            Submit::Paste { url, code } => {
                assert!(url.len() <= MAX_SUBMIT_URL);
                assert!(url.contains("clipboard"));
                assert!(!url.contains("AAAA"));
                assert_eq!(code, long);
            }
            other => panic!("{other:?}"),
        }
        // The cut-over is exactly at 6,000 characters.
        let fits = |n: usize| {
            let code = format!("OC1-{}", "A".repeat(n));
            matches!(submit_link(page, &file, &code).unwrap(), Submit::Open(_))
        };
        let mut n = 1000;
        while fits(n) {
            n += 1;
        }
        let Submit::Open(url) =
            submit_link(page, &file, &format!("OC1-{}", "A".repeat(n - 1))).unwrap()
        else {
            panic!();
        };
        assert!(url.len() <= MAX_SUBMIT_URL && url.len() > MAX_SUBMIT_URL - 4);
    }

    #[test]
    fn query_encoding() {
        assert_eq!(encode_query("a b&c=d/é\n"), "a%20b%26c%3Dd%2F%C3%A9%0A");
        assert_eq!(encode_query("OC1-Ab_9~."), "OC1-Ab_9~.");
    }
}
