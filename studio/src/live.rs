//! Connection to the engine (shared memory) and the background conflicts monitor.

use crate::system::{self, Conflict, KeptOff};
use chroma_core::{Control, Inventory, Status, ipc::StudioLink, now_ms};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// Status older than this means the engine is gone (it publishes about 10 Hz).
const STALE_MS: u64 = 4000;

pub struct Engine {
    link: Option<StudioLink>,
    buf: Vec<u8>,
    last_status_seq: u64,
    pub status: Option<Status>,
    probed: Option<Instant>,
    running: bool,
}

impl Engine {
    pub fn connect() -> Self {
        Self {
            link: StudioLink::open().ok(),
            buf: Vec::with_capacity(16 * 1024),
            last_status_seq: 0,
            status: None,
            probed: None,
            running: false,
        }
    }

    /// Cheap per-frame poll: copies the status only when its sequence changed and
    /// returns a new inventory when the engine published one.
    pub fn poll(&mut self) -> Option<Inventory> {
        let now = Instant::now();
        if self
            .probed
            .is_none_or(|t| now.duration_since(t) > Duration::from_secs(1))
        {
            self.probed = Some(now);
            self.running = chroma_core::ipc::engine_running();
            if self.link.is_none() {
                self.link = StudioLink::open().ok();
            }
        }
        let link = self.link.as_mut()?;
        if let Some(seq) = link.status.read(&mut self.buf)
            && seq != self.last_status_seq
        {
            self.last_status_seq = seq;
            if let Ok(status) = serde_json::from_slice::<Status>(&self.buf) {
                self.status = Some(status);
            }
        }
        if self
            .status
            .as_ref()
            .is_some_and(|s| now_ms().abs_diff(s.timestamp_ms) > STALE_MS)
        {
            self.status = None;
        }
        link.inventory()
    }

    /// The engine is alive when it holds its instance lock and publishes fresh status.
    pub fn alive(&self) -> bool {
        self.running || self.status.is_some()
    }

    pub fn send(&mut self, control: &Control) -> bool {
        self.link
            .as_mut()
            .is_some_and(|link| link.send(control).is_ok())
    }
}

#[derive(Default)]
struct Shared {
    list: Vec<Conflict>,
    kept_off: Vec<KeptOff>,
    closing: bool,
    result: Option<Result<String, String>>,
    demo_closed: Vec<&'static str>,
}

/// Polls `system::conflicts()` every 3 s on a background thread and runs
/// `close_conflicts` off the UI thread.
#[derive(Clone)]
pub struct Conflicts {
    shared: Arc<Mutex<Shared>>,
    demo: bool,
}

impl Conflicts {
    pub fn start(ctx: eframe::egui::Context, demo: bool) -> Self {
        let this = Self {
            shared: Arc::default(),
            demo,
        };
        let worker = this.clone();
        let _ = thread::Builder::new()
            .name("conflicts".into())
            .spawn(move || {
                loop {
                    let list = worker.snapshot();
                    let kept_off = worker.kept_off_snapshot();
                    let changed = {
                        let mut s = worker.shared.lock().unwrap_or_else(|e| e.into_inner());
                        let changed = s.list != list || s.kept_off != kept_off;
                        s.list = list;
                        s.kept_off = kept_off;
                        changed
                    };
                    if changed {
                        ctx.request_repaint();
                    }
                    thread::sleep(Duration::from_secs(3));
                }
            });
        this
    }

    fn snapshot(&self) -> Vec<Conflict> {
        if self.demo {
            let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            crate::demo::CONFLICTS
                .iter()
                .filter(|c| !s.demo_closed.contains(&c.id))
                .cloned()
                .collect()
        } else {
            system::conflicts()
                .into_iter()
                .filter(|c| c.running > 0)
                .collect()
        }
    }

    fn kept_off_snapshot(&self) -> Vec<KeptOff> {
        if self.demo {
            Vec::new()
        } else {
            system::kept_off()
        }
    }

    /// Vendor services OpenChroma keeps off across restarts (with a restore).
    pub fn kept_off(&self) -> Vec<KeptOff> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .kept_off
            .clone()
    }

    pub fn list(&self) -> Vec<Conflict> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list
            .clone()
    }

    pub fn count(&self) -> usize {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list
            .len()
    }

    pub fn closing(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closing
    }

    pub fn result(&self) -> Option<Result<String, String>> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .result
            .clone()
    }

    pub fn clear_result(&self) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).result = None;
    }

    pub fn close(&self, ids: Vec<&'static str>, ctx: eframe::egui::Context) {
        self.run(Action::Close, ids, ctx);
    }

    /// Disables the vendors' lighting services across restarts (one UAC prompt).
    pub fn keep_off(&self, ids: Vec<&'static str>, ctx: eframe::egui::Context) {
        self.run(Action::KeepOff, ids, ctx);
    }

    /// Restores services OpenChroma kept off (one UAC prompt).
    pub fn restore(&self, ids: Vec<&'static str>, ctx: eframe::egui::Context) {
        self.run(Action::Restore, ids, ctx);
    }

    fn run(&self, action: Action, ids: Vec<&'static str>, ctx: eframe::egui::Context) {
        {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if s.closing || ids.is_empty() {
                return;
            }
            s.closing = true;
            s.result = None;
        }
        let worker = self.clone();
        let _ = thread::Builder::new()
            .name("close-conflicts".into())
            .spawn(move || {
                let result = match (worker.demo, action) {
                    (true, _) => {
                        thread::sleep(Duration::from_millis(1600));
                        Ok(format!(
                            "Demo mode: nothing was changed. In normal use {} would now be {}.",
                            names(&ids),
                            match action {
                                Action::Close => "closed until you sign in again",
                                Action::KeepOff => "kept off, also after a restart",
                                Action::Restore => "restored",
                            }
                        ))
                    }
                    (false, Action::Close) => system::close_conflicts(&ids),
                    (false, Action::KeepOff) => system::keep_off(&ids),
                    (false, Action::Restore) => system::restore_services(&ids),
                };
                let list = {
                    let mut s = worker.shared.lock().unwrap_or_else(|e| e.into_inner());
                    if worker.demo {
                        s.demo_closed.extend(ids.iter().copied());
                    }
                    s.closing = false;
                    s.result = Some(result);
                    drop(s);
                    worker.snapshot()
                };
                let kept_off = worker.kept_off_snapshot();
                {
                    let mut s = worker.shared.lock().unwrap_or_else(|e| e.into_inner());
                    s.list = list;
                    s.kept_off = kept_off;
                }
                ctx.request_repaint();
            });
    }
}

#[derive(Clone, Copy)]
enum Action {
    Close,
    KeepOff,
    Restore,
}

fn names(ids: &[&str]) -> String {
    let names: Vec<&str> = crate::demo::CONFLICTS
        .iter()
        .filter(|c| ids.contains(&c.id))
        .map(|c| c.name)
        .collect();
    if names.is_empty() {
        "the selected programs".into()
    } else {
        names.join(", ")
    }
}
