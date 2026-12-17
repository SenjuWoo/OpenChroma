//! Save scheduling and small files the studio keeps beside `settings.json`.

use chroma_core::Inventory;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const SAVE_DELAY: Duration = Duration::from_millis(500);
const INVENTORY_CACHE: &str = "inventory-cache.json";

/// Debounces settings writes: every change pushes the deadline back; the write happens
/// once the user has been still for `delay`.
#[derive(Debug)]
pub struct SaveScheduler {
    delay: Duration,
    due: Option<Instant>,
}

impl SaveScheduler {
    pub fn new(delay: Duration) -> Self {
        Self { delay, due: None }
    }

    pub fn touch(&mut self, now: Instant) {
        self.due = Some(now + self.delay);
    }

    /// Time left until the save is due, for repaint scheduling.
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        self.due.map(|due| due.saturating_duration_since(now))
    }

    /// Returns true exactly once when the deadline has passed.
    pub fn take_due(&mut self, now: Instant) -> bool {
        match self.due {
            Some(due) if now >= due => {
                self.due = None;
                true
            }
            _ => false,
        }
    }

    /// Returns true if anything is pending (used on exit).
    pub fn take_pending(&mut self) -> bool {
        self.due.take().is_some()
    }
}

/// Moves an invalid `settings.json` aside so the studio can start with defaults
/// without destroying the user's file. Earlier copies are kept. Returns the new path.
pub fn quarantine_settings(dir: &Path) -> Option<PathBuf> {
    let from = dir.join("settings.json");
    if !from.exists() {
        return None;
    }
    let to = dir.join(format!("settings.{}.bad.json", chroma_core::now_ms()));
    fs::rename(&from, &to).ok().map(|_| to)
}

pub fn load_inventory_cache(dir: &Path) -> Option<Inventory> {
    let bytes = fs::read(dir.join(INVENTORY_CACHE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save_inventory_cache(dir: &Path, inventory: &Inventory) -> Result<(), String> {
    let bytes = serde_json::to_vec(inventory).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let temp = dir.join(format!("inventory-cache-{}.tmp", std::process::id()));
    fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&temp, dir.join(INVENTORY_CACHE)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_waits_for_the_user_to_be_still() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut s = SaveScheduler::new(SAVE_DELAY);
        assert_eq!(s.due_in(start), None);
        assert!(!s.take_due(start + ms(10_000)), "nothing to save");
        s.touch(start);
        s.touch(start + ms(300));
        assert_eq!(s.due_in(start + ms(300)), Some(ms(500)));
        assert!(
            !s.take_due(start + ms(600)),
            "deadline moved by the second touch"
        );
        assert!(s.take_due(start + ms(800)));
        assert!(!s.take_due(start + ms(900)), "fires once");
        assert_eq!(s.due_in(start), None);
        s.touch(start);
        assert!(s.take_pending());
        assert!(!s.take_pending());
    }

    #[test]
    fn inventory_cache_round_trip_and_quarantine() {
        let dir = std::env::temp_dir().join(format!("openchroma-studio-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load_inventory_cache(&dir).is_none());
        let inv = crate::demo::inventory();
        save_inventory_cache(&dir, &inv).unwrap();
        assert_eq!(load_inventory_cache(&dir), Some(inv));

        assert_eq!(quarantine_settings(&dir), None);
        fs::write(dir.join("settings.json"), b"{broken").unwrap();
        let bad = quarantine_settings(&dir).unwrap();
        assert_eq!(fs::read(&bad).unwrap(), b"{broken");
        assert!(!dir.join("settings.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
