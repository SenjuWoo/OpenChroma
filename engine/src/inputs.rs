//! Session inputs read on the control thread only (ADR-018): the agent's key ring and
//! override, and the needs the engine publishes back. Device workers never touch these
//! channels; they get an `Arc` snapshot through `Shared`.

use chroma_core::{
    DeviceInfo, KeyEvent, NeedsMsg, Override, Scene,
    bus::{Channel, Event},
    ipc::{self, KeyRing},
    keys,
};

pub struct Inputs {
    input: Channel,
    overrides: Channel,
    needs: Channel,
    needs_event: Event,
    pub input_event: Event,
    pub override_event: Event,
    scratch: Vec<u8>,
    ring_seq: u64,
    /// Outline positions of the current ring, kept so a moved keyboard re-maps them.
    ring: Vec<KeyEvent>,
    published: Option<NeedsMsg>,
}

impl Inputs {
    pub fn open() -> std::io::Result<Self> {
        Ok(Self {
            input: ipc::channel(ipc::INPUT)?,
            overrides: ipc::channel(ipc::OVERRIDE)?,
            needs: ipc::channel(ipc::NEEDS)?,
            needs_event: Event::open(ipc::EVENT_NEEDS)?,
            input_event: Event::open(ipc::EVENT_INPUT)?,
            override_event: Event::open(ipc::EVENT_OVERRIDE)?,
            scratch: Vec::with_capacity(512),
            ring_seq: 0,
            ring: Vec::new(),
            published: None,
        })
    }

    /// New key presses since the last call, as canvas events; `None` when unchanged.
    pub fn keys(&mut self, devices: &[DeviceInfo], scene: &Scene) -> Option<Vec<KeyEvent>> {
        self.input.read_new(&mut self.scratch)?;
        let ring = KeyRing::decode(&self.scratch, chroma_core::now_ms())?;
        if ring.seq == self.ring_seq {
            return None;
        }
        self.ring_seq = ring.seq;
        self.ring = ring.keys;
        Some(self.canvas_keys(devices, scene))
    }

    /// The current ring mapped through the current keyboard placement.
    pub fn canvas_keys(&self, devices: &[DeviceInfo], scene: &Scene) -> Vec<KeyEvent> {
        to_canvas(&self.ring, devices, scene)
    }

    /// The agent's override if it changed. A malformed or out-of-range message clears
    /// any override (lights go back to the user's scene), never applies half of it.
    pub fn override_changed(&mut self) -> Option<Override> {
        self.overrides.read_new(&mut self.scratch)?;
        Some(
            serde_json::from_slice::<Override>(&self.scratch)
                .ok()
                .filter(valid)
                .unwrap_or_default(),
        )
    }

    /// Publishes what the active effect reads, only when it changed.
    pub fn publish_needs(&mut self, needs: NeedsMsg) {
        if self.published == Some(needs) {
            return;
        }
        if ipc::send_json(&mut self.needs, &needs, &mut self.scratch).is_ok() {
            self.published = Some(needs);
            self.needs_event.set();
        }
    }
}

fn valid(o: &Override) -> bool {
    o.dim
        .is_none_or(|d| d.is_finite() && (0.0..=1.0).contains(&d))
        && o.look.as_ref().is_none_or(|s| s.validate().is_ok())
        && o.reason.chars().count() <= 80
}

/// Maps outline positions through the first keyboard's placement.
pub fn to_canvas(ring: &[KeyEvent], devices: &[DeviceInfo], scene: &Scene) -> Vec<KeyEvent> {
    ring.iter()
        .map(|k| {
            let [x, y] = keys::to_canvas(devices, scene, [k.x, k.y]);
            KeyEvent {
                at_ms: k.at_ms,
                x,
                y,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_reads_a_written_key_ring_as_canvas_events() {
        let mut inputs = Inputs::open().unwrap();
        let mut writer = ipc::channel(ipc::INPUT).unwrap();
        let now = chroma_core::now_ms();
        let mut ring = KeyRing::default();
        ring.push(KeyEvent {
            at_ms: now,
            x: 0.0,
            y: 0.5,
        });
        ring.push(KeyEvent {
            at_ms: now,
            x: 1.0,
            y: 0.5,
        });
        // Make this test's ring unique among parallel runs on the shared channel.
        ring.seq = now ^ u64::from(std::process::id()) << 20;
        let mut bytes = Vec::new();
        ring.encode(&mut bytes);
        writer.write(&bytes).unwrap();
        let keys = inputs.keys(&[], &Scene::default()).expect("new ring seen");
        assert_eq!(keys.len(), 2);
        assert!(
            keys[0].x < keys[1].x,
            "left key left of right key on the canvas"
        );
        assert!(keys.iter().all(|k| (0.0..=1.0).contains(&k.y)));
        assert!(inputs.keys(&[], &Scene::default()).is_none(), "seen once");
    }

    #[test]
    fn hostile_override_is_dropped_whole() {
        let bad = Override {
            dim: Some(f32::NAN),
            enabled: Some(false),
            ..Default::default()
        };
        assert!(!valid(&bad));
        let look = Scene {
            speed: 99.0,
            ..Scene::default()
        };
        assert!(!valid(&Override {
            look: Some(look),
            ..Default::default()
        }));
        assert!(valid(&Override {
            enabled: Some(false),
            reason: "PC locked".into(),
            ..Default::default()
        }));
    }
}
