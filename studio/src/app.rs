//! Studio state, the frame loop, the top bar and the desk canvas.

use crate::{
    demo,
    desk::{self, BG, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix},
    geometry,
    live::{Conflicts, Engine},
    persist::{self, SAVE_DELAY, SaveScheduler},
    profiles, system, widgets,
};
use chroma_core::{
    Config, Control, DeviceInfo, DeviceState, Effect, Inventory, Kind, Placement, Rgb, Scene,
    Status,
};
use eframe::egui::{
    self, Align, Align2, Color32, Frame, Id, Layout, Margin, Order, Pos2, Rect, Sense, Vec2, pos2,
    vec2,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawer {
    Conflicts,
    Settings,
    Library,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Good,
    Warn,
}

pub struct Toast {
    pub text: String,
    pub tone: Tone,
    pub born: Instant,
    pub life: Duration,
}

#[derive(Clone, Copy)]
enum Drag {
    None,
    Move { d: usize, p: usize, grab: [f32; 2] },
    Rotate { d: usize, p: usize },
}

#[derive(Clone, Copy)]
pub struct RegionDrag {
    pub led: u32,
    pub resize: bool,
    pub grab: [f32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaintTool {
    Brush,
    Eraser,
    /// Takes the colour of the next LED clicked, then goes back to the brush.
    Pick,
}

/// Paint mode for one device: clicks and drags on its LEDs paint them.
pub struct Paint {
    /// Device key; paint mode ends when another device is selected.
    pub device: String,
    pub color: Rgb,
    pub tool: PaintTool,
    /// Pointer position of the previous painted frame, so fast strokes leave no gaps.
    last: Option<Pos2>,
    /// The current press picked a colour: it paints nothing until released.
    picking: bool,
}

impl Paint {
    pub fn new(device: String, color: Rgb) -> Self {
        Self {
            device,
            color,
            tool: PaintTool::Brush,
            last: None,
            picking: false,
        }
    }
}

pub struct Studio {
    pub demo: bool,
    pub cfg: Config,
    base_inventory: Inventory,
    pub inventory: Inventory,
    keys: Vec<Vec<String>>,
    engine: Option<Engine>,
    engine_alive: bool,
    /// The last control message hit a busy channel and goes out again next frame.
    resend: bool,
    /// Settings could not be opened at start; saving would overwrite a possibly good file.
    read_only: bool,
    /// While read-only: when to try loading the settings file again.
    next_reload: Option<Instant>,
    pub status: Option<Status>,
    status_tick: Option<Instant>,
    pub conflicts: Conflicts,
    save: SaveScheduler,
    revision: u64,
    started: Instant,
    home: PathBuf,
    pub selected: Option<(String, String)>,
    drag: Drag,
    guides: [Option<f32>; 2],
    pub drawer: Option<Drawer>,
    pub rename: Option<String>,
    pub rename_error: Option<String>,
    confirm_delete: bool,
    rename_fresh: bool,
    pub toasts: Vec<Toast>,
    pub colors: Vec<Vec<Rgb>>,
    pub grid: Vec<Rgb>,
    pub preview_grid: Vec<Rgb>,
    grid_tick: Option<Instant>,
    /// Fades the preview between the engine's ten pictures a second.
    follower: chroma_core::screen::Follower,
    pub autostart: Option<bool>,
    /// (this copy is the installed one, installed version), read once.
    pub install_info: Option<(bool, Option<String>)>,
    /// Pending start-up query or change (a change may wait on a UAC prompt), off the
    /// UI thread. The flag is true for a change.
    pub autostart_job: Option<(std::sync::mpsc::Receiver<Result<bool, String>>, bool)>,
    /// Pending engine start, off the UI thread (it may wait a few seconds).
    launch_job: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    /// For waking the UI from worker threads.
    egui_ctx: egui::Context,
    /// Set by widgets during a frame when something on screen is animating.
    pub animating: bool,
    order: Vec<(usize, usize)>,
    pub region_drag: Option<RegionDrag>,
    /// Paint mode for the selected device (S5).
    pub paint: Option<Paint>,
    /// Device name being typed in the inspector: (device key, text).
    pub name_edit: Option<(String, String)>,
    pub agent_link: AgentLink,
    /// Key presses from the tray agent mapped to the canvas, so the desk preview shows
    /// ripples and key glow as they happen on the hardware.
    pub live_keys: Vec<chroma_core::KeyEvent>,
    /// Closing because the tray asked to quit (no hint, no keep-running).
    quitting: bool,
    // S2/S3: layer editor and effect library.
    pub editor: crate::editor::EditorState,
    /// Drafts of the layers drawn on top of any effect.
    pub overlays: crate::overlays_ui::OverlayState,
    pub library: crate::library::LibraryState,
}

/// Effect clock shared with the engine's notion of wall time (milliseconds of the day),
/// kept small so f32 stays precise.
pub fn effect_time() -> f32 {
    chroma_core::clock_secs()
}

pub fn state_text(state: DeviceState) -> &'static str {
    match state {
        DeviceState::Starting => "Starting",
        DeviceState::Active => "Active",
        DeviceState::Idle => "Idle",
        DeviceState::Busy => "Busy, in use by another app",
        DeviceState::Gone => "Disconnected",
        DeviceState::Rejected => "Not recognised",
        DeviceState::Disabled => "Disabled",
        DeviceState::Error => "Error",
    }
}

pub fn state_color(state: DeviceState) -> Color32 {
    match state {
        DeviceState::Active => MINT,
        DeviceState::Idle | DeviceState::Starting => desk::SKY,
        DeviceState::Busy => desk::AMBER,
        DeviceState::Error => desk::CORAL,
        DeviceState::Gone | DeviceState::Rejected | DeviceState::Disabled => FAINT,
    }
}

impl Studio {
    pub fn new(cc: &eframe::CreationContext<'_>, demo: bool, args: &[String]) -> Self {
        let ctx = cc.egui_ctx.clone();
        let home = chroma_core::home();
        let mut toasts = Vec::new();
        let mut toast = |text: String, tone: Tone, secs: u64| {
            toasts.push(Toast {
                text,
                tone,
                born: Instant::now(),
                life: Duration::from_secs(secs),
            })
        };
        let mut read_only = false;
        let mut cfg = match chroma_core::load() {
            Ok(cfg) => cfg,
            Err(chroma_core::LoadError::Unreadable(e)) => {
                // The file may be fine (locked by another program): never overwrite it.
                read_only = true;
                toast(
                    format!(
                        "Your settings couldn't be opened ({e}). Your lights keep their current look; OpenChroma keeps trying and won't save changes until the file opens."
                    ),
                    Tone::Warn,
                    14,
                );
                Config::default()
            }
            Err(chroma_core::LoadError::Invalid(e)) => {
                let kept = persist::quarantine_settings(&home);
                toast(
                    format!(
                        "Your settings were damaged ({e}), so OpenChroma started with defaults.{}",
                        match &kept {
                            Some(path) => format!(
                                " The old file was kept as {}.",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            ),
                            None => String::new(),
                        }
                    ),
                    Tone::Warn,
                    14,
                );
                Config::default()
            }
        };
        profiles::ensure(&mut cfg);
        let mut launch_job = None;
        let (engine, base_inventory) = if demo {
            (None, demo::inventory())
        } else {
            let engine = Engine::connect();
            if !chroma_core::ipc::engine_running() {
                launch_job = Some(launch_in_background(ctx.clone()));
                toast("Starting the lighting engine".into(), Tone::Info, 5);
            }
            (
                Some(engine),
                persist::load_inventory_cache(&home).unwrap_or_default(),
            )
        };
        let mut preview_grid = Vec::new();
        demo::grid(2.0, &mut preview_grid);
        let mut studio = Self {
            demo,
            revision: chroma_core::now_ms().max(cfg.revision),
            cfg,
            base_inventory,
            inventory: Inventory::default(),
            keys: Vec::new(),
            engine,
            engine_alive: false,
            resend: false,
            read_only,
            next_reload: read_only.then(|| Instant::now() + RELOAD_EVERY),
            status: None,
            status_tick: None,
            conflicts: Conflicts::start(ctx.clone(), demo),
            save: SaveScheduler::new(SAVE_DELAY),
            started: Instant::now(),
            home,
            selected: None,
            drag: Drag::None,
            guides: [None; 2],
            drawer: None,
            rename: None,
            rename_error: None,
            confirm_delete: false,
            rename_fresh: false,
            toasts,
            colors: Vec::new(),
            grid: Vec::new(),
            preview_grid,
            grid_tick: None,
            follower: Default::default(),
            autostart: None,
            install_info: None,
            autostart_job: None,
            launch_job,
            agent_link: AgentLink::open(&ctx, demo),
            live_keys: Vec::new(),
            quitting: false,
            egui_ctx: ctx,
            animating: false,
            order: Vec::new(),
            region_drag: None,
            paint: None,
            name_edit: None,
            editor: crate::editor::EditorState::default(),
            overlays: Default::default(),
            library: crate::library::LibraryState::new(demo),
        };
        studio.rebuild_inventory();
        if demo {
            studio.demo_setup(args);
        }
        // Defaults stand in for unreadable settings: they must not replace the look the
        // engine already shows.
        if !studio.read_only {
            studio.send();
        }
        studio
    }

    /// Retries an unreadable settings file (locked by another program at start) and
    /// switches to it once it opens.
    fn retry_settings(&mut self, now: Instant) {
        let Some(at) = self.next_reload else {
            return;
        };
        if now < at {
            self.egui_ctx.request_repaint_after(at - now);
            return;
        }
        match chroma_core::load() {
            Ok(mut cfg) => {
                profiles::ensure(&mut cfg);
                self.revision = self.revision.max(cfg.revision);
                self.cfg = cfg;
                self.read_only = false;
                self.next_reload = None;
                self.rebuild_inventory();
                self.send();
                self.toasts
                    .retain(|t| !t.text.starts_with("Your settings couldn't be opened"));
                self.toast("Your settings opened and are saved again", Tone::Info);
            }
            Err(chroma_core::LoadError::Unreadable(_)) => {
                self.next_reload = Some(now + RELOAD_EVERY);
                self.egui_ctx.request_repaint_after(RELOAD_EVERY);
            }
            // A damaged file is not this path's to repair; the next start quarantines it.
            Err(chroma_core::LoadError::Invalid(_)) => self.next_reload = None,
        }
    }

    /// Demo-only flags for reproducible screenshots:
    /// `--effect <name>`, `--select <device>/<part>`, `--drawer conflicts|settings|library`,
    /// `--editor`, `--extra-devices` (an experimental mouse and a generic LampArray),
    /// `--name <device>=<name>`, `--paint` (paint mode on the selected device).
    fn demo_setup(&mut self, args: &[String]) {
        let value = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .map(|s| s.to_ascii_lowercase())
        };
        if args.iter().any(|a| a == "--extra-devices") {
            self.base_inventory.devices.extend(demo::extra_devices());
            self.rebuild_inventory();
        }
        if let Some(at) = args.iter().position(|a| a == "--name")
            && let Some((key, name)) = args.get(at + 1).and_then(|s| s.split_once('='))
        {
            let _ = self.cfg.set_device_name(key, name);
        }
        if let Some(name) = value("--effect")
            && let Some(effect) = Effect::ALL
                .into_iter()
                .find(|e| e.label().to_ascii_lowercase().starts_with(&name))
        {
            self.cfg.scene.effect = effect;
        }
        if let Some(sel) = value("--select")
            && let Some((d, p)) = sel.split_once('/')
            && let Some((d, p)) = self.find(d, p)
        {
            self.select(d, p);
        }
        if args.iter().any(|a| a == "--paint")
            && let Some((d, _)) = self.selected_idx()
        {
            let dev = &self.inventory.devices[d];
            let key = dev.key.clone();
            let leds = dev.led_count() as u32;
            let settings = self.cfg.scene.devices.entry(key.clone()).or_default();
            for (i, color) in (0..leds.min(12)).zip(widgets::SWATCHES.iter().cycle()) {
                settings.led_colors.insert(i, *color);
            }
            self.paint = Some(Paint::new(key, widgets::SWATCHES[5]));
        }
        match value("--drawer").as_deref() {
            Some("conflicts") => self.toggle_drawer(Drawer::Conflicts),
            Some("settings") => self.toggle_drawer(Drawer::Settings),
            Some("library") => self.toggle_drawer(Drawer::Library),
            _ => {}
        }
        self.community_demo(args);
        if args.iter().any(|a| a == "--editor") {
            // Not `open_editor`: demo flags never schedule a settings save.
            self.customise();
            self.show_editor();
        }
    }

    // ---------------------------------------------------------------------------------
    // Model plumbing.

    /// Applies user strip lengths to adjustable parts so the canvas shows them at once;
    /// the engine republishes the same layout when it applies the change.
    pub fn rebuild_inventory(&mut self) {
        let mut inv = self.base_inventory.clone();
        for d in &mut inv.devices {
            let Some(settings) = self.cfg.scene.devices.get(&d.key) else {
                continue;
            };
            for p in &mut d.parts.iter_mut().filter(|p| p.adjustable) {
                let chain = settings
                    .components
                    .get(&p.key)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if let Some((extent, points)) = chroma_core::components::chain_layout(
                    chain,
                    chroma_core::components::MAX_COMPONENT_LEDS,
                ) {
                    (p.extent, p.points) = (extent, points);
                } else if let Some(n) = settings.strip_length(&p.key)
                    && n as usize != p.points.len()
                {
                    p.points = demo::strip_points(n as usize);
                }
            }
        }
        self.keys = inv
            .devices
            .iter()
            .map(|d| {
                d.parts
                    .iter()
                    .map(|p| Scene::placement_key(&d.key, &p.key))
                    .collect()
            })
            .collect();
        self.inventory = inv;
        if let Some((d, p)) = &self.selected
            && self.find(d, p).is_none()
        {
            self.selected = None;
        }
    }

    pub fn find(&self, device: &str, part: &str) -> Option<(usize, usize)> {
        let d = self
            .inventory
            .devices
            .iter()
            .position(|x| x.key == device)?;
        let p = self.inventory.devices[d]
            .parts
            .iter()
            .position(|x| x.key == part)?;
        Some((d, p))
    }

    pub fn selected_idx(&self) -> Option<(usize, usize)> {
        let (d, p) = self.selected.as_ref()?;
        self.find(d, p)
    }

    pub fn select(&mut self, d: usize, p: usize) {
        let dev = &self.inventory.devices[d];
        self.selected = Some((dev.key.clone(), dev.parts[p].key.clone()));
    }

    /// The name shown for a device: the user's name, else the model name.
    pub fn device_title(&self, dev: &DeviceInfo) -> String {
        match self.cfg.device_names.get(&dev.key) {
            Some(name) if !name.trim().is_empty() => name.clone(),
            _ => model_title(dev),
        }
    }

    /// Desk label of a part, using the device's shown name.
    pub fn part_label(&self, dev: &DeviceInfo, part: &chroma_core::PartInfo) -> String {
        let named = self.cfg.device_names.contains_key(&dev.key);
        part_label(&self.device_title(dev), named, dev, part)
    }

    /// Index of the device in paint mode, if it is still in the inventory.
    pub fn paint_device(&self) -> Option<usize> {
        let paint = self.paint.as_ref()?;
        self.inventory
            .devices
            .iter()
            .position(|d| d.key == paint.device)
    }

    /// The colour an LED shows: its paint, else what the preview renders right now.
    fn led_color(&self, d: usize, index: u32) -> Option<Rgb> {
        let dev = &self.inventory.devices[d];
        self.cfg
            .scene
            .devices
            .get(&dev.key)
            .and_then(|s| s.led_colors.get(&index).copied())
            .or_else(|| self.colors.get(d)?.get(index as usize).copied())
    }

    /// Applies the paint tool to the LEDs under a stroke from the previous pointer
    /// position to `pos`. `erase` is the right button, `pick` the Alt key.
    fn paint_stroke(&mut self, d: usize, rect: Rect, pos: Pos2, erase: bool, pick: bool) {
        let reach = PAINT_REACH / rect.height();
        let frac = |p: Pos2| {
            [
                (p.x - rect.left()) / rect.width(),
                (p.y - rect.top()) / rect.height(),
            ]
        };
        let Some(paint) = self.paint.as_ref() else {
            return;
        };
        let last = paint.last;
        let tool = if paint.picking || pick {
            PaintTool::Pick
        } else if erase {
            PaintTool::Eraser
        } else {
            paint.tool
        };
        let dev = &self.inventory.devices[d];
        let place = |p: usize| self.placement(d, p);
        if tool == PaintTool::Pick {
            // Only the press picks; the brush takes over afterwards.
            if last.is_none()
                && let Some(index) = geometry::nearest_led(dev, place, frac(pos), reach)
                && let Some(color) = self.led_color(d, index)
                && let Some(paint) = self.paint.as_mut()
            {
                paint.color = color;
                paint.tool = PaintTool::Brush;
            }
            if let Some(paint) = self.paint.as_mut() {
                paint.last = Some(pos);
                paint.picking = true;
            }
            return;
        }
        // Sample the stroke every few pixels so a quick drag paints every LED it crosses.
        let from = last.unwrap_or(pos);
        let steps = ((pos - from).length() / 4.0).ceil().max(1.0) as usize;
        let mut hits = Vec::new();
        for s in 0..=steps {
            let at = from + (pos - from) * (s as f32 / steps as f32);
            if let Some(index) = geometry::nearest_led(dev, place, frac(at), reach)
                && !hits.contains(&index)
            {
                hits.push(index);
            }
        }
        let key = dev.key.clone();
        let color = self.paint.as_ref().map_or([255; 3], |p| p.color);
        let mut changed = false;
        if !hits.is_empty() {
            let settings = self.cfg.scene.devices.entry(key.clone()).or_default();
            for index in hits {
                changed |= if tool == PaintTool::Eraser {
                    settings.led_colors.remove(&index).is_some()
                } else {
                    settings.led_colors.insert(index, color) != Some(color)
                };
            }
            if self.cfg.scene.devices.get(&key) == Some(&chroma_core::DeviceSettings::default()) {
                self.cfg.scene.devices.remove(&key);
            }
        }
        if let Some(paint) = self.paint.as_mut() {
            paint.last = Some(pos);
        }
        if changed {
            self.changed();
        }
    }

    pub fn placement(&self, d: usize, p: usize) -> Placement {
        self.cfg
            .scene
            .placements
            .get(&self.keys[d][p])
            .copied()
            .unwrap_or(self.inventory.devices[d].parts[p].home)
    }

    fn set_placement(&mut self, d: usize, p: usize, place: Placement) {
        let extent = self.inventory.devices[d].parts[p].extent;
        let place = geometry::clamp(place, extent);
        let key = self.keys[d][p].clone();
        if self.cfg.scene.placements.get(&key) != Some(&place) {
            self.cfg.scene.placements.insert(key, place);
            self.changed();
        }
    }

    /// Call after every user change: the engine gets it immediately, the disk later.
    /// Commands forwarded by the tray agent (ADR-016 item 1) and a quit request.
    fn poll_agent(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        if self
            .agent_link
            .quit
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let Some(ch) = self.agent_link.commands.as_mut() else {
            return;
        };
        let mut scratch = Vec::new();
        if let Some(msg) = chroma_core::ipc::recv_json::<chroma_core::CommandMsg>(ch, &mut scratch)
            && msg.seq != self.agent_link.seq
        {
            self.agent_link.seq = msg.seq;
            if msg.command.apply(&mut self.cfg) {
                self.changed();
            }
        }
    }

    /// Banner shown while automation changes the lighting (ADR-016 item 4).
    fn override_banner(&mut self, ui: &mut egui::Ui) {
        let reason = self
            .status
            .as_ref()
            .map(|s| s.override_reason.clone())
            .unwrap_or_default();
        if reason.is_empty() || !self.engine_alive {
            return;
        }
        egui::Panel::top("override")
            .exact_size(34.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(desk::RAISED).inner_margin(Margin {
                left: 22,
                right: 18,
                top: 6,
                bottom: 6,
            }))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Automation is changing your lighting: {reason}"
                        ))
                        .font(desk::regular(13.5))
                        .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Pause automation").clicked()
                            && chroma_core::Command::PauseAutomation(true).apply(&mut self.cfg)
                        {
                            self.changed();
                            self.toast(
                                "Automation paused. Resume it from the tray icon or Settings.",
                                Tone::Info,
                            );
                        }
                    });
                });
            });
    }

    pub fn changed(&mut self) {
        self.revision += 1;
        // Now rather than at the delayed save: a tray command in between reads all profiles.
        profiles::sync_active(&mut self.cfg);
        self.send();
        self.save.touch(Instant::now());
    }

    fn send(&mut self) {
        let control = Control {
            revision: self.revision,
            enabled: self.cfg.enabled,
            scene: self.cfg.scene.clone(),
            experimental: self.cfg.experimental_devices,
            power_saver: self.cfg.power_saver,
        };
        if let Some(engine) = self.engine.as_mut() {
            // A busy channel (lock timeout) is retried on the next frame.
            self.resend = self.engine_alive && !engine.send(&control);
        }
    }

    fn persist(&mut self) {
        profiles::sync_active(&mut self.cfg);
        if self.read_only {
            return;
        }
        // The tray agent also writes settings while no studio is open; the shared lock
        // keeps the two writers from interleaving.
        let lock = chroma_core::bus::Lock::open("settings");
        let held = lock.as_ref().ok().map(|l| l.acquire(2000));
        if let Some(Err(e)) = &held {
            self.toast(format!("Couldn't save settings: {e}"), Tone::Warn);
            return;
        }
        if let Err(e) = chroma_core::save(&mut self.cfg) {
            self.toast(format!("Couldn't save settings: {e}"), Tone::Warn);
        }
        drop(held);
        // A restarted engine loads this revision from disk; live updates must stay above it.
        self.revision = self.revision.max(self.cfg.revision);
    }

    pub fn toast(&mut self, text: impl Into<String>, tone: Tone) {
        let text = text.into();
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast {
            text,
            tone,
            born: Instant::now(),
            life: Duration::from_secs(6),
        });
    }

    pub fn device_status(&self, key: &str) -> Option<&chroma_core::DeviceStatus> {
        self.status.as_ref()?.devices.iter().find(|s| s.key == key)
    }

    pub fn engine_alive(&self) -> bool {
        self.demo || self.engine_alive
    }

    pub fn start_engine(&mut self) {
        if self.launch_job.is_some() {
            return;
        }
        self.launch_job = Some(launch_in_background(self.egui_ctx.clone()));
        self.toast("Starting the lighting engine", Tone::Info);
    }

    fn poll_jobs(&mut self) {
        if let Some(job) = &self.launch_job {
            match job.try_recv() {
                Ok(result) => {
                    self.launch_job = None;
                    if let Err(e) = result {
                        self.toast(format!("Couldn't start the engine: {e}"), Tone::Warn);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.launch_job = None,
            }
        }
    }

    /// Reads whether the engine starts at sign-in, off the UI thread.
    pub fn query_autostart(&mut self) {
        if self.autostart_job.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.egui_ctx.clone();
        let _ = std::thread::Builder::new()
            .name("autostart-query".into())
            .spawn(move || {
                let _ = tx.send(Ok(system::autostart_enabled()));
                ctx.request_repaint();
            });
        self.autostart_job = Some((rx, false));
    }

    pub fn signal(&mut self, event: &str, done: &str) {
        if self.demo {
            self.toast("Demo mode: there is no engine to talk to", Tone::Info);
            return;
        }
        match chroma_core::ipc::signal(event) {
            Ok(()) => self.toast(done.to_string(), Tone::Good),
            Err(e) => self.toast(format!("Couldn't reach the engine: {e}"), Tone::Warn),
        }
    }

    // ---------------------------------------------------------------------------------
    // Per-frame data.

    fn poll(&mut self, now: Instant) {
        if self.demo {
            let screen = self.cfg.enabled && self.cfg.scene.programs().needs().screen;
            if screen
                && self
                    .grid_tick
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(33))
            {
                self.grid_tick = Some(now);
                demo::grid(self.started.elapsed().as_secs_f32(), &mut self.grid);
            } else if !screen {
                self.grid.clear();
            }
            if self
                .status_tick
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250))
            {
                self.status_tick = Some(now);
                self.status = Some(demo::status(
                    &self.inventory,
                    &self.cfg.scene,
                    self.cfg.enabled,
                    10_800 + self.started.elapsed().as_secs(),
                    &self.grid,
                ));
            }
            return;
        }
        if self.resend {
            self.send();
        }
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let motion = chroma_core::screen::Motion {
            smoothing_ms: self.cfg.scene.smoothing_ms,
            guard: self.cfg.scene.flicker_guard,
        };
        let inventory = engine.poll();
        let alive = engine.alive();
        if engine.status != self.status {
            self.status = engine.status.clone();
            let cells = self.status.as_ref().map_or(&[][..], |s| &s.grid);
            let cells = cells.iter().map(|c| c.map(f32::from));
            self.follower.feed(now, motion, cells);
        }
        self.follower.look(now, 0.0, motion, &mut self.grid);
        if alive && !self.engine_alive {
            // The engine (re)appeared: make sure it renders the current scene, with a
            // revision above anything it loaded from disk.
            let engine_rev = self.status.as_ref().map_or(0, |s| s.revision);
            self.revision = self.revision.max(self.cfg.revision).max(engine_rev) + 1;
            self.send();
        }
        self.engine_alive = alive;
        if let Some(inv) = inventory
            && inv != self.base_inventory
        {
            if let Err(e) = persist::save_inventory_cache(&self.home, &inv) {
                self.toast(format!("Couldn't cache the device list: {e}"), Tone::Warn);
            }
            self.base_inventory = inv;
            self.rebuild_inventory();
        }
    }

    fn render_leds(&mut self, t: f32) {
        self.colors
            .resize_with(self.inventory.devices.len(), Vec::new);
        let programs = self.cfg.scene.programs();
        let frame = chroma_core::Frame {
            grid: &self.grid,
            keys: &self.live_keys,
            ..chroma_core::Frame::at(t, chroma_core::now_ms())
        };
        for (d, out) in self.inventory.devices.iter().zip(self.colors.iter_mut()) {
            if self.cfg.enabled {
                self.cfg
                    .scene
                    .render(d, programs.for_device(&d.key), &frame, out);
            } else {
                out.clear();
                out.resize(d.led_count(), [0; 3]);
            }
        }
    }

    // ---------------------------------------------------------------------------------
    // Top bar.

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top")
            .exact_size(64.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG).inner_margin(Margin {
                left: 22,
                right: 18,
                top: 14,
                bottom: 10,
            }))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    desk::logo(ui.painter(), rect.center(), 10.5);
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("OpenChroma")
                            .font(desk::strong(17.0))
                            .color(TEXT),
                    );
                    ui.add_space(22.0);
                    self.profile_menu(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let mut on = self.cfg.enabled;
                        if widgets::toggle(ui, &mut on)
                            .on_hover_text("Turn all OpenChroma lighting on or off")
                            .changed()
                        {
                            self.cfg.enabled = on;
                            self.changed();
                        }
                        ui.label(
                            egui::RichText::new("Lighting")
                                .font(desk::regular(13.5))
                                .color(if on { TEXT } else { MUTED }),
                        );
                        ui.add_space(8.0);
                        let open = self.drawer == Some(Drawer::Settings);
                        if widgets::icon_button(ui, 34.0, open, |p, c, col| {
                            desk::icon::gear(p, c, 18.0, col)
                        })
                        .on_hover_text("Settings and diagnostics")
                        .clicked()
                        {
                            self.toggle_drawer(Drawer::Settings);
                        }
                        let open = self.drawer == Some(Drawer::Library);
                        if widgets::icon_button(ui, 34.0, open, |p, c, col| {
                            crate::library::icon(p, c, 18.0, col)
                        })
                        .on_hover_text("My library: saved and shared effects")
                        .clicked()
                        {
                            self.toggle_drawer(Drawer::Library);
                        }
                        self.conflicts_button(ui);
                        ui.add_space(4.0);
                        self.engine_chip(ui);
                    });
                });
            });
    }

    pub fn toggle_drawer(&mut self, which: Drawer) {
        self.drawer = if self.drawer == Some(which) {
            None
        } else {
            Some(which)
        };
        if self.drawer == Some(Drawer::Settings) {
            self.query_autostart();
        }
    }

    fn engine_chip(&mut self, ui: &mut egui::Ui) {
        let (dot, text) = if self.demo {
            (desk::SKY, "Demo mode".to_string())
        } else if self.engine_alive {
            let cpu = self.status.as_ref().map_or(0.0, |s| s.cpu);
            (MINT, format!("Engine running  ·  {cpu:.1}% CPU"))
        } else {
            (desk::AMBER, "Engine offline".to_string())
        };
        widgets::chip(ui, Some(dot), &text);
    }

    fn conflicts_button(&mut self, ui: &mut egui::Ui) {
        let count = self.conflicts.count();
        let open = self.drawer == Some(Drawer::Conflicts);
        let text = match count {
            0 => "No conflicts".to_string(),
            1 => "1 app may interfere".to_string(),
            n => format!("{n} apps may interfere"),
        };
        let galley = ui.painter().layout_no_wrap(
            text,
            desk::regular(12.5),
            if count > 0 { TEXT } else { MUTED },
        );
        let size = vec2(galley.size().x + 44.0, 32.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
        let p = ui.painter();
        let fill = if open {
            desk::MINT_DEEP
        } else {
            mix(RAISED, desk::CONTROL, hot)
        };
        p.rect_filled(rect, 16, fill);
        let icon_color = if count > 0 { desk::AMBER } else { MUTED };
        desk::icon::shield(
            p,
            pos2(rect.left() + 18.0, rect.center().y),
            15.0,
            icon_color,
        );
        p.galley(
            pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
            galley,
            TEXT,
        );
        if resp
            .on_hover_text("Other lighting software that can fight over your devices")
            .clicked()
        {
            self.toggle_drawer(Drawer::Conflicts);
        }
    }

    fn profile_menu(&mut self, ui: &mut egui::Ui) {
        let name = self.cfg.active_profile.clone();
        let galley = ui
            .painter()
            .layout_no_wrap(name.clone(), desk::strong(13.5), TEXT);
        let size = vec2(galley.size().x + 92.0, 34.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
        let p = ui.painter();
        p.rect_filled(rect, 17, mix(RAISED, desk::CONTROL, hot));
        p.text(
            pos2(rect.left() + 14.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Profile",
            desk::regular(12.5),
            FAINT,
        );
        p.galley(
            pos2(rect.left() + 64.0, rect.center().y - galley.size().y / 2.0),
            galley,
            TEXT,
        );
        desk::icon::chevron_down(p, pos2(rect.right() - 16.0, rect.center().y), 16.0, MUTED);
        if resp.clicked() {
            self.rename = None;
            self.rename_error = None;
            self.confirm_delete = false;
        }
        let mut action: Option<ProfileAction> = None;
        egui::Popup::from_toggle_button_response(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .width(240.0)
            .show(|ui| {
                ui.set_min_width(240.0);
                widgets::caption(ui, "Profiles");
                let names: Vec<String> = self.cfg.profiles.keys().cloned().collect();
                ui.spacing_mut().item_spacing.y = 2.0;
                for n in &names {
                    let active = *n == self.cfg.active_profile;
                    let (rect, row) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                    let hot = ui.ctx().animate_bool_responsive(row.id, row.hovered());
                    let p = ui.painter();
                    let fill = if active {
                        desk::MINT_DEEP
                    } else {
                        alpha(desk::CONTROL, hot)
                    };
                    p.rect_filled(rect, 8, fill);
                    let font = if active {
                        desk::strong(13.5)
                    } else {
                        desk::regular(13.5)
                    };
                    let name = widgets::one_line(p, n.clone(), font, TEXT, rect.width() - 44.0);
                    p.galley(
                        pos2(rect.left() + 10.0, rect.center().y - name.size().y / 2.0),
                        name,
                        TEXT,
                    );
                    if active {
                        desk::icon::check(
                            p,
                            pos2(rect.right() - 16.0, rect.center().y),
                            14.0,
                            MINT,
                        );
                    }
                    if row.clicked() && !active {
                        action = Some(ProfileAction::Switch(n.clone()));
                    }
                }
                ui.add_space(6.0);
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter()
                    .rect_filled(line, 0, Color32::from_white_alpha(12));
                ui.add_space(2.0);
                if let Some(buffer) = self.rename.as_mut() {
                    widgets::caption(ui, "New name");
                    let output = egui::TextEdit::singleline(buffer)
                        .desired_width(f32::INFINITY)
                        .char_limit(profiles::MAX_NAME)
                        .show(ui);
                    if self.rename_fresh {
                        // Select the whole name so typing replaces it.
                        self.rename_fresh = false;
                        let mut state = output.state;
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(buffer.chars().count()),
                            )));
                        state.store(ui.ctx(), output.response.id);
                    }
                    output.response.request_focus();
                    if let Some(err) = &self.rename_error {
                        ui.label(
                            egui::RichText::new(err)
                                .font(desk::regular(12.0))
                                .color(desk::CORAL),
                        );
                    }
                    ui.horizontal(|ui| {
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if widgets::primary(ui, "Rename").clicked() || enter {
                            action = Some(ProfileAction::Rename(buffer.clone()));
                        }
                        if widgets::ghost(ui, "Cancel").clicked() {
                            action = Some(ProfileAction::CancelRename);
                        }
                    });
                } else {
                    let item = |ui: &mut egui::Ui, text: &str, enabled: bool| {
                        ui.add_enabled(
                            enabled,
                            egui::Button::new(text)
                                .fill(Color32::TRANSPARENT)
                                .corner_radius(8)
                                .min_size(vec2(ui.available_width(), 28.0)),
                        )
                        .clicked()
                    };
                    if item(ui, "New profile", true) {
                        action = Some(ProfileAction::New);
                    }
                    if item(ui, "Duplicate", true) {
                        action = Some(ProfileAction::Duplicate);
                    }
                    if item(ui, "Rename", true) {
                        action = Some(ProfileAction::StartRename);
                    }
                    let can_delete = self.cfg.profiles.len() > 1;
                    if self.confirm_delete {
                        let confirm = ui.add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "Delete \"{}\" for good",
                                    self.cfg.active_profile
                                ))
                                .color(desk::CORAL),
                            )
                            .fill(alpha(desk::CORAL, 0.12))
                            .corner_radius(8)
                            .min_size(vec2(ui.available_width(), 28.0)),
                        );
                        if confirm.clicked() {
                            action = Some(ProfileAction::Delete);
                        }
                    } else if item(ui, "Delete", can_delete) {
                        self.confirm_delete = true;
                    }
                }
            });
        if let Some(action) = action {
            self.profile_action(action, ui.ctx());
        }
    }

    fn profile_action(&mut self, action: ProfileAction, ctx: &egui::Context) {
        let active = self.cfg.active_profile.clone();
        match action {
            ProfileAction::Switch(name) => {
                if profiles::switch(&mut self.cfg, &name) {
                    self.after_profile_change();
                }
                egui::Popup::close_all(ctx);
            }
            ProfileAction::New => {
                let name = profiles::create(&mut self.cfg);
                self.after_profile_change();
                self.rename = Some(name);
                self.rename_error = None;
                self.rename_fresh = true;
            }
            ProfileAction::Duplicate => {
                if let Some(name) = profiles::duplicate(&mut self.cfg, &active) {
                    self.after_profile_change();
                    self.toast(format!("Created \"{name}\""), Tone::Good);
                }
                egui::Popup::close_all(ctx);
            }
            ProfileAction::StartRename => {
                self.rename = Some(active);
                self.rename_error = None;
                self.rename_fresh = true;
            }
            ProfileAction::Rename(new) => match profiles::rename(&mut self.cfg, &active, &new) {
                Ok(()) => {
                    self.rename = None;
                    self.rename_error = None;
                    self.changed();
                    egui::Popup::close_all(ctx);
                }
                Err(e) => self.rename_error = Some(e),
            },
            ProfileAction::CancelRename => {
                self.rename = None;
                self.rename_error = None;
            }
            ProfileAction::Delete => {
                self.confirm_delete = false;
                if profiles::delete(&mut self.cfg, &active) {
                    self.after_profile_change();
                    self.toast(format!("Deleted \"{active}\""), Tone::Info);
                }
                egui::Popup::close_all(ctx);
            }
        }
    }

    fn after_profile_change(&mut self) {
        self.rebuild_inventory();
        self.changed();
    }

    // ---------------------------------------------------------------------------------
    // Centre: header, banner, canvas and devices.

    fn center(&mut self, ui: &mut egui::Ui, t: f32) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin {
                left: 22,
                right: 10,
                top: 4,
                bottom: 18,
            }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        widgets::title(ui, "My desk");
                        let leds: usize = self.inventory.devices.iter().map(|d| d.led_count()).sum();
                        let text = match self.paint_device() {
                            Some(d) => format!(
                                "Painting {}  ·  Click or drag over its lights, right-click to clear, Esc to stop",
                                self.device_title(&self.inventory.devices[d])
                            ),
                            None => format!(
                                "{} devices · {} lights  ·  Drag to arrange, scroll to resize, R to rotate",
                                self.inventory.devices.len(),
                                leds
                            ),
                        };
                        widgets::caption(ui, text);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.reset_layout_button(ui);
                    });
                });
                ui.add_space(10.0);
                if !self.engine_alive() {
                    self.engine_banner(ui);
                    ui.add_space(10.0);
                }
                let strip_h = 118.0;
                let avail = ui.available_size();
                let max_h = (avail.y - strip_h - 18.0).max(160.0);
                let w = avail.x.min(max_h * 16.0 / 9.0);
                let h = w * 9.0 / 16.0;
                let (row, _) = ui.allocate_exact_size(vec2(avail.x, h), Sense::hover());
                let rect = Rect::from_center_size(row.center(), vec2(w, h));
                self.canvas(ui, rect, t);
                ui.add_space(18.0);
                self.device_strip(ui);
            });
    }

    fn reset_layout_button(&mut self, ui: &mut egui::Ui) {
        let resp = widgets::ghost(ui, "Reset layout");
        egui::Popup::from_toggle_button_response(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .show(|ui| {
                ui.set_max_width(250.0);
                ui.label(
                    egui::RichText::new("Move every device back to its default spot?").color(TEXT),
                );
                widgets::caption(ui, "Effects and colours are not changed.");
                ui.add_space(4.0);
                if widgets::primary(ui, "Reset layout").clicked() {
                    self.cfg.scene.placements.clear();
                    self.changed();
                    egui::Popup::close_all(ui.ctx());
                }
            });
    }

    fn engine_banner(&mut self, ui: &mut egui::Ui) {
        Frame::new()
            .fill(Color32::from_rgb(38, 33, 24))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    desk::icon::warning(ui.painter(), r.center(), 16.0, desk::AMBER);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(
                            egui::RichText::new("The lighting engine isn't running")
                                .font(desk::strong(13.5))
                                .color(TEXT),
                        );
                        widgets::caption(
                            ui,
                            "You can keep editing. Changes apply as soon as the engine starts.",
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary(ui, "Start engine").clicked() {
                            self.start_engine();
                        }
                    });
                });
            });
    }

    fn canvas(&mut self, ui: &mut egui::Ui, rect: Rect, t: f32) {
        let ctx = ui.ctx().clone();
        let resp = ui.interact(rect, Id::unique("desk-canvas"), Sense::click_and_drag());
        let frac = |p: Pos2| {
            [
                (p.x - rect.left()) / rect.width(),
                (p.y - rect.top()) / rect.height(),
            ]
        };
        let px = |f: [f32; 2]| {
            pos2(
                rect.left() + f[0] * rect.width(),
                rect.top() + f[1] * rect.height(),
            )
        };

        // Draw order: big parts first so small ones stay on top and easy to grab;
        // the selected part last.
        self.order.clear();
        for (d, dev) in self.inventory.devices.iter().enumerate() {
            for p in 0..dev.parts.len() {
                self.order.push((d, p));
            }
        }
        let sel = self.selected_idx();
        let area = |s: &Self, (d, p): (usize, usize)| {
            let part = &s.inventory.devices[d].parts[p];
            let sc = s.placement(d, p).scale;
            part.extent[0] * part.extent[1] * sc * sc
        };
        let mut order = std::mem::take(&mut self.order);
        order.sort_by(|a, b| {
            (Some(*a) == sel)
                .cmp(&(Some(*b) == sel))
                .then(area(self, *b).total_cmp(&area(self, *a)))
        });

        let pad = 8.0 / rect.height();
        let hit_at = |s: &Self, pos: Pos2| {
            let f = frac(pos);
            order.iter().rev().copied().find(|&(d, p)| {
                let part = &s.inventory.devices[d].parts[p];
                geometry::hit(s.placement(d, p), part.extent, f, pad)
            })
        };
        let painter_for = |s: &Self, d: usize, p: usize| {
            let part = &s.inventory.devices[d].parts[p];
            let place = s.placement(d, p);
            (
                px([place.x, place.y]),
                vec2(
                    part.extent[0] * place.scale * rect.width(),
                    part.extent[1] * place.scale * rect.height(),
                ),
                place.rotation.to_radians(),
            )
        };
        let handle_pos = |s: &Self, (d, p): (usize, usize)| {
            let (center, size, angle) = painter_for(s, d, p);
            let (sn, cs) = angle.sin_cos();
            let off = vec2(0.0, -size.y / 2.0 - 22.0);
            center + vec2(cs * off.x - sn * off.y, sn * off.x + cs * off.y)
        };

        // Paint mode: the pointer paints LEDs of one device and never moves parts.
        let paint_dev = self.paint_device();
        let pointer = resp.hover_pos();
        let hovered = if matches!(self.drag, Drag::None) && paint_dev.is_none() {
            pointer.and_then(|p| hit_at(self, p))
        } else {
            None
        };
        let over_handle = paint_dev.is_none()
            && sel
                .zip(pointer)
                .is_some_and(|(s, p)| handle_pos(self, s).distance(p) < 12.0);

        // --- interaction ---
        let mut paint_hover = None;
        if let Some(d) = paint_dev {
            let reach = PAINT_REACH / rect.height();
            paint_hover = pointer.and_then(|p| {
                geometry::nearest_led(
                    &self.inventory.devices[d],
                    |q| self.placement(d, q),
                    frac(p),
                    reach,
                )
            });
            if resp.is_pointer_button_down_on()
                && let Some(pos) = resp.interact_pointer_pos().or(pointer)
            {
                let (erase, pick) = ctx.input(|i| {
                    (
                        i.pointer.button_down(egui::PointerButton::Secondary),
                        i.modifiers.alt,
                    )
                });
                self.paint_stroke(d, rect, pos, erase, pick);
                self.animating = true;
            } else if let Some(paint) = self.paint.as_mut() {
                paint.last = None;
                paint.picking = false;
            }
        }
        if paint_dev.is_none() && resp.drag_started() {
            let origin = ctx.input(|i| i.pointer.press_origin()).or(pointer);
            if let Some(o) = origin {
                if let Some(s) = sel.filter(|&s| handle_pos(self, s).distance(o) < 12.0) {
                    self.drag = Drag::Rotate { d: s.0, p: s.1 };
                } else if let Some((d, p)) = hit_at(self, o) {
                    self.select(d, p);
                    let place = self.placement(d, p);
                    let f = frac(o);
                    self.drag = Drag::Move {
                        d,
                        p,
                        grab: [place.x - f[0], place.y - f[1]],
                    };
                }
            }
        }
        self.guides = [None; 2];
        if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            match self.drag {
                Drag::Move { d, p, grab } if d < self.keys.len() && p < self.keys[d].len() => {
                    let f = frac(pos);
                    let mut place = self.placement(d, p);
                    let (mut x, mut y) = (f[0] + grab[0], f[1] + grab[1]);
                    if !ctx.input(|i| i.modifiers.alt) {
                        let mut xs = vec![0.5];
                        let mut ys = vec![0.5];
                        for &(od, op) in &order {
                            if (od, op) != (d, p) {
                                let o = self.placement(od, op);
                                xs.push(o.x);
                                ys.push(o.y);
                            }
                        }
                        let (sx, gx) = geometry::snap(x, &xs, 6.0 / rect.width());
                        let (sy, gy) = geometry::snap(y, &ys, 6.0 / rect.height());
                        (x, y) = (sx, sy);
                        self.guides = [gx, gy];
                    }
                    place.x = x;
                    place.y = y;
                    self.set_placement(d, p, place);
                }
                Drag::Rotate { d, p } if d < self.keys.len() && p < self.keys[d].len() => {
                    let place = self.placement(d, p);
                    let c = px([place.x, place.y]);
                    let v = pos - c;
                    let mut deg = v.y.atan2(v.x).to_degrees() + 90.0;
                    deg = if ctx.input(|i| i.modifiers.shift) {
                        geometry::snap_angle(deg, 15.0)
                    } else {
                        geometry::snap_angle(deg, 1.0)
                    };
                    self.set_placement(
                        d,
                        p,
                        Placement {
                            rotation: deg,
                            ..place
                        },
                    );
                }
                _ => {}
            }
        }
        if resp.drag_stopped() {
            self.drag = Drag::None;
        }
        if paint_dev.is_some() {
            // Clicks belong to the brush.
        } else if resp.double_clicked() {
            if let Some((d, p)) = hovered {
                let key = self.keys[d][p].clone();
                if self.cfg.scene.placements.remove(&key).is_some() {
                    self.changed();
                }
                self.select(d, p);
            }
        } else if resp.clicked() {
            match hovered {
                Some((d, p)) => self.select(d, p),
                None => self.selected = None,
            }
        }
        if let Some((d, p)) = hovered
            && resp.hovered()
        {
            let scroll = ctx.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                let place = self.placement(d, p);
                let scale = (place.scale * (scroll * 0.0018).exp())
                    .clamp(geometry::MIN_SCALE, geometry::MAX_SCALE);
                self.set_placement(d, p, Placement { scale, ..place });
            }
        }
        if let Some((d, p)) = self.selected_idx()
            && !ctx.egui_wants_keyboard_input()
            && self.drawer.is_none()
        {
            let (dx, dy, rot, esc, shift) = ctx.input(|i| {
                let step = 1.0;
                let mut dx = 0.0;
                let mut dy = 0.0;
                if i.key_pressed(egui::Key::ArrowLeft) {
                    dx -= step;
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    dx += step;
                }
                if i.key_pressed(egui::Key::ArrowUp) {
                    dy -= step;
                }
                if i.key_pressed(egui::Key::ArrowDown) {
                    dy += step;
                }
                let rot = if i.key_pressed(egui::Key::R) {
                    if i.modifiers.shift { -15.0 } else { 15.0 }
                } else {
                    0.0
                };
                (
                    dx,
                    dy,
                    rot,
                    i.key_pressed(egui::Key::Escape),
                    i.modifiers.shift,
                )
            });
            if paint_dev.is_some() {
                // Esc leaves paint mode first; arrows and R never move a part meanwhile.
                if esc {
                    self.paint = None;
                }
            } else if dx != 0.0 || dy != 0.0 || rot != 0.0 {
                let place = self.placement(d, p);
                let nudge = if shift { 0.02 } else { 0.004 };
                self.set_placement(
                    d,
                    p,
                    Placement {
                        x: place.x + dx * nudge,
                        y: place.y + dy * nudge * 16.0 / 9.0,
                        rotation: geometry::snap_angle(place.rotation + rot, 1.0),
                        ..place
                    },
                );
            }
            if esc && paint_dev.is_none() {
                self.selected = None;
            }
        }
        let sel = self.selected_idx();
        if paint_dev.is_some() {
            if paint_hover.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else if !matches!(self.drag, Drag::None) {
            self.animating = true;
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if over_handle {
            ctx.set_cursor_icon(egui::CursorIcon::Alias);
        } else if hovered.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        // --- painting ---
        let painter = ui.painter_at(rect.expand(30.0));
        desk::shadow(&painter, rect, 20.0, 34.0, 140);
        let scene = &self.cfg.scene;
        let enabled = self.cfg.enabled;
        let program = scene.program();
        let frame = chroma_core::Frame {
            grid: &self.grid,
            keys: &self.live_keys,
            ..chroma_core::Frame::at(t, chroma_core::now_ms())
        };
        desk::field(&painter, rect, 20.0, BG, |u, v| {
            if enabled {
                desk::rgb(scene.shade(&program, u, v, &frame))
            } else {
                Color32::BLACK
            }
        });
        desk::dot_grid(&painter, rect.shrink(18.0), 22.0);
        painter.rect_stroke(
            rect,
            20,
            desk::line(1.0, Color32::from_white_alpha(12)),
            egui::StrokeKind::Inside,
        );

        let mut views = Vec::with_capacity(order.len());
        for &(d, p) in &order {
            let dev = &self.inventory.devices[d];
            let part = &dev.parts[p];
            let offset: usize = dev.parts[..p].iter().map(|x| x.points.len()).sum();
            let colors = self
                .colors
                .get(d)
                .and_then(|c| c.get(offset..offset + part.points.len()))
                .unwrap_or(&[]);
            let (center, size, angle) = painter_for(self, d, p);
            let key = &self.keys[d][p];
            let hover = ctx.animate_bool_with_time(
                Id::unique(("hover", key)),
                hovered == Some((d, p)),
                0.12,
            );
            let select =
                ctx.animate_bool_with_time(Id::unique(("sel", key)), sel == Some((d, p)), 0.16);
            let on = scene.devices.get(&dev.key).is_none_or(|s| s.enabled);
            views.push((
                d,
                p,
                desk::PartPaint {
                    kind: part.kind,
                    center,
                    size,
                    angle,
                    points: &part.points,
                    colors,
                    enabled: on,
                    hover,
                    select,
                },
            ));
        }
        for (_, _, v) in &views {
            v.paint_under(&painter);
        }
        for (_, _, v) in &views {
            v.paint(&painter);
        }
        for (d, p, v) in &views {
            let dev = &self.inventory.devices[*d];
            let part = &dev.parts[*p];
            let show = part.kind != Kind::Strip || v.hover > 0.0 || v.select > 0.0;
            if !show {
                continue;
            }
            let label = self.part_label(dev, part);
            let color = mix(mix(FAINT, MUTED, v.hover), MINT, v.select);
            let galley = painter.layout_no_wrap(label, desk::regular(12.0), color);
            let at = v.label_anchor() - vec2(galley.size().x / 2.0, 0.0);
            let back = Rect::from_min_size(at, galley.size()).expand2(vec2(7.0, 2.0));
            painter.add(
                egui::epaint::RectShape::filled(back, 9, alpha(BG, 0.55)).with_blur_width(6.0),
            );
            painter.galley(at, galley, color);
        }
        if self.inventory.devices.is_empty() {
            painter.text(
                rect.center() - vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                "Waiting for devices",
                desk::strong(16.0),
                MUTED,
            );
            painter.text(
                rect.center() + vec2(0.0, 14.0),
                Align2::CENTER_CENTER,
                "They appear here as soon as the lighting engine finds them.",
                desk::regular(12.5),
                FAINT,
            );
        }
        // Snap guides.
        for (i, g) in self.guides.iter().enumerate() {
            if let Some(g) = g {
                let (a, b) = if i == 0 {
                    (px([*g, 0.0]), px([*g, 1.0]))
                } else {
                    (px([0.0, *g]), px([1.0, *g]))
                };
                painter.extend(egui::Shape::dashed_line(
                    &[a, b],
                    desk::line(1.0, alpha(MINT, 0.55)),
                    6.0,
                    5.0,
                ));
            }
        }
        // Rotation handle.
        if let Some((_, _, v)) = views
            .iter()
            .find(|(d, p, _)| Some((*d, *p)) == sel && paint_dev.is_none())
        {
            let k = v.select;
            let h = v.rotate_handle();
            painter.line_segment([v.top_mid(), h], desk::line(1.2, alpha(MINT, 0.6 * k)));
            let hot = ctx.animate_bool_responsive(Id::unique("rot-handle"), over_handle);
            painter.circle_filled(h, 6.0 + hot * 1.5, alpha(desk::BG, k));
            painter.circle_stroke(h, 6.0 + hot * 1.5, desk::line(1.6, alpha(MINT, k)));
        }
        // Tooltip.
        if let (Some((d, p)), Some(pos)) = (hovered, pointer)
            && !over_handle
        {
            let dev = &self.inventory.devices[d];
            let part = &dev.parts[p];
            let title = if dev.parts.len() > 1 {
                format!("{} · {}", self.device_title(dev), part.name)
            } else {
                self.device_title(dev)
            };
            let n = part.points.len();
            let sub = match n {
                0 => "No lights set · change the length in the device panel".to_string(),
                1 => "1 light".to_string(),
                n => format!("{n} lights"),
            };
            tooltip(&ctx, pos, &title, &sub);
        }
        // Paint mode: ring the LED under the pointer in the tool's colour.
        if let (Some(d), Some(index)) = (paint_dev, paint_hover) {
            let dev = &self.inventory.devices[d];
            if let Some((p, i)) = dev.led_position(index) {
                let part = &dev.parts[p];
                let at = px(chroma_core::map_point(
                    self.placement(d, p),
                    part.extent,
                    part.points[i],
                ));
                let (ring, sub) = match self.paint.as_ref().map(|p| p.tool) {
                    Some(PaintTool::Eraser) => (desk::CORAL, "Clear"),
                    Some(PaintTool::Pick) => (TEXT, "Pick up colour"),
                    _ => (
                        desk::rgb(self.paint.as_ref().map_or([255; 3], |p| p.color)),
                        "Paint",
                    ),
                };
                painter.circle_stroke(at, 9.0, desk::line(3.0, alpha(BG, 0.8)));
                painter.circle_stroke(at, 8.0, desk::line(2.0, ring));
                if let Some(pos) = pointer {
                    let painted = scene
                        .devices
                        .get(&dev.key)
                        .is_some_and(|s| s.led_colors.contains_key(&index));
                    let title = format!(
                        "Light {}{}",
                        index + 1,
                        if painted { " · painted" } else { "" }
                    );
                    tooltip(&ctx, pos, &title, sub);
                }
            }
        }
        drop(views);
        self.order = order;
    }

    fn device_strip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            widgets::section(ui, "Devices");
            if let Some(s) = &self.status
                && !self.demo
            {
                widgets::caption(ui, format!("engine {}", s.version));
            }
        });
        ui.add_space(2.0);
        let n = self.inventory.devices.len();
        // Devices the engine found but could never open (busy, not recognised) have no
        // layout yet; they still get a card so the user sees why.
        let orphans: Vec<chroma_core::DeviceStatus> = self
            .status
            .iter()
            .flat_map(|s| s.devices.iter())
            .filter(|s| !self.inventory.devices.iter().any(|d| d.key == s.key))
            .cloned()
            .collect();
        if n == 0 && orphans.is_empty() {
            widgets::body(
                ui,
                "No devices yet. They appear here as soon as the engine finds them.",
            );
            return;
        }
        let gap = 10.0;
        let avail = ui.available_width();
        let cards = (n + orphans.len()) as f32;
        let w = ((avail - gap * (cards - 1.0)) / cards).clamp(160.0, 300.0);
        let sel_dev = self.selected_idx().map(|(d, _)| d);
        let mut clicked = None;
        egui::ScrollArea::horizontal()
            .id_salt("devices")
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for d in 0..n {
                        let dev = &self.inventory.devices[d];
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, 70.0), Sense::click());
                        let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
                        let sel = ui
                            .ctx()
                            .animate_bool_responsive(resp.id.with("sel"), sel_dev == Some(d));
                        let p = ui.painter();
                        p.rect_filled(rect, 14, mix(desk::SURFACE, RAISED, hot.max(sel * 0.6)));
                        if sel > 0.0 {
                            p.rect_stroke(
                                rect,
                                14,
                                desk::line(1.2, alpha(MINT, sel * 0.8)),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let (state, hz) = match self.device_status(&dev.key) {
                            Some(s) => (Some(s.state), s.hz),
                            None => (None, 0.0),
                        };
                        let dot = state.map_or(FAINT, state_color);
                        widgets::status_dot(p, pos2(rect.left() + 18.0, rect.top() + 22.0), dot);
                        let max_w = rect.width() - 44.0;
                        let name = widgets::one_line(
                            p,
                            self.device_title(dev),
                            desk::strong(13.5),
                            TEXT,
                            max_w,
                        );
                        p.galley(pos2(rect.left() + 32.0, rect.top() + 13.0), name, TEXT);
                        let state_line = match state {
                            Some(s) if hz > 0.0 && s != DeviceState::Disabled => {
                                format!("{}  ·  {hz:.0} Hz", state_text(s))
                            }
                            Some(s) => state_text(s).to_string(),
                            None => "Waiting for the engine".to_string(),
                        };
                        let tone = if state == Some(DeviceState::Busy) {
                            desk::AMBER
                        } else {
                            MUTED
                        };
                        let line =
                            widgets::one_line(p, state_line, desk::regular(12.0), tone, max_w);
                        p.galley(pos2(rect.left() + 32.0, rect.top() + 34.0), line, tone);
                        let mut info_w = max_w;
                        if dev.experimental {
                            let badge = widgets::badge(
                                p,
                                pos2(rect.right() - 10.0, rect.top() + 48.0),
                                "Experimental",
                            );
                            info_w -= badge.width() + 6.0;
                        }
                        let info = widgets::one_line(
                            p,
                            format!("{} lights · {}", dev.led_count(), dev.vendor),
                            desk::regular(11.5),
                            FAINT,
                            info_w,
                        );
                        p.galley(pos2(rect.left() + 32.0, rect.top() + 51.0), info, FAINT);
                        let mut hint = match self.device_status(&dev.key) {
                            Some(s) if !s.error.is_empty() => s.error.clone(),
                            _ => dev.detail.clone(),
                        };
                        if self.cfg.device_names.contains_key(&dev.key) {
                            hint = format!("{}\n{hint}", model_title(dev));
                        }
                        let resp = resp.on_hover_text(hint);
                        if resp.clicked() {
                            clicked = Some(d);
                        }
                    }
                    for orphan in &orphans {
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, 70.0), Sense::hover());
                        let p = ui.painter();
                        p.rect_filled(rect, 14, desk::SURFACE);
                        widgets::status_dot(
                            p,
                            pos2(rect.left() + 18.0, rect.top() + 22.0),
                            state_color(orphan.state),
                        );
                        let max_w = rect.width() - 44.0;
                        let title = match self.cfg.device_names.get(&orphan.key) {
                            Some(name) if !name.trim().is_empty() => name.clone(),
                            _ if orphan.name.is_empty() => orphan.key.clone(),
                            _ => orphan.name.clone(),
                        };
                        let name = widgets::one_line(p, title, desk::strong(13.5), TEXT, max_w);
                        p.galley(pos2(rect.left() + 32.0, rect.top() + 13.0), name, TEXT);
                        let tone = if orphan.state == DeviceState::Busy {
                            desk::AMBER
                        } else {
                            MUTED
                        };
                        let line = widgets::one_line(
                            p,
                            state_text(orphan.state).to_string(),
                            desk::regular(12.0),
                            tone,
                            max_w,
                        );
                        p.galley(pos2(rect.left() + 32.0, rect.top() + 34.0), line, tone);
                        if !orphan.error.is_empty() {
                            resp.on_hover_text(orphan.error.clone());
                        }
                    }
                });
            });
        if let Some(d) = clicked {
            if sel_dev == Some(d) {
                self.selected = None;
            } else {
                self.select(d, 0);
            }
        }
    }

    fn schedule_repaint(&mut self, ctx: &egui::Context, now: Instant) {
        let (minimized, focused) = ctx.input(|i| {
            let v = i.viewport();
            (v.minimized.unwrap_or(false), v.focused.unwrap_or(true))
        });
        let animated = self.cfg.enabled && !self.cfg.scene.programs().is_static();
        let after = if minimized {
            Duration::from_secs(1)
        } else if self.animating || self.conflicts.closing() || (animated && focused) {
            Duration::from_micros(16_600)
        } else if animated {
            // Another window is in front: half the rate keeps the preview alive for half
            // the work. Input still repaints at once.
            Duration::from_micros(33_200)
        } else {
            Duration::from_millis(500)
        };
        let after = self
            .save
            .due_in(now)
            .map_or(after, |d| after.min(d + Duration::from_millis(1)));
        // egui subtracts one predicted frame from the delay; add it back so 16 ms means
        // ~60 Hz instead of "immediately".
        let predicted = ctx.input(|i| i.predicted_dt).clamp(0.0, 0.05);
        ctx.request_repaint_after(after + Duration::from_secs_f32(predicted));
    }
}

enum ProfileAction {
    Switch(String),
    New,
    Duplicate,
    StartRename,
    Rename(String),
    CancelRename,
    Delete,
}

/// How often an unreadable settings file is tried again.
const RELOAD_EVERY: Duration = Duration::from_secs(2);

/// How close (in pixels) the pointer must be to an LED to paint it.
pub const PAINT_REACH: f32 = 16.0;

/// Desk label of a part. `title` is the device's shown name; `named` says whether the
/// user named it (then it replaces the model in "model · part" labels too).
pub fn part_label(
    title: &str,
    named: bool,
    dev: &DeviceInfo,
    part: &chroma_core::PartInfo,
) -> String {
    let same_kind = dev.parts.iter().filter(|p| p.kind == part.kind).count();
    if part.kind == dev.kind && same_kind == 1 {
        title.to_string()
    } else if part.kind == dev.kind {
        part.name.clone()
    } else if named {
        format!("{title} · {}", part.name)
    } else {
        format!("{} · {}", dev.model, part.name)
    }
}

/// Whether the device is driven by the generic HID LampArray driver (ADR-023).
pub fn is_lamparray(dev: &DeviceInfo) -> bool {
    dev.model.starts_with("lamparray-")
}

/// What kind of device it is, in a few words.
pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Keyboard => "Keyboard",
        Kind::Mouse => "Mouse",
        Kind::Speaker => "Speakers",
        Kind::Motherboard => "Motherboard or case",
        Kind::Strip => "Strip or fans",
        Kind::Monitor => "Monitor",
        Kind::Headset => "Headset",
        Kind::Gpu => "Graphics card",
        Kind::Memory => "Memory",
        Kind::Generic => "Lighting device",
    }
}

/// The model name shown when the user has not named the device. A LampArray device
/// without a product name is called by its kind and USB id instead of "LampArray".
pub fn model_title(dev: &DeviceInfo) -> String {
    match dev.name.strip_prefix("LampArray ") {
        Some(id) if is_lamparray(dev) => format!("{} {id}", kind_label(dev.kind)),
        _ if dev.name.trim().is_empty() => dev.model.clone(),
        _ => dev.name.clone(),
    }
}

/// Floating label near the pointer, painted on the tooltip layer.
pub fn tooltip(ctx: &egui::Context, pos: Pos2, title: &str, sub: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::unique("desk-tip")));
    let t = painter.layout_no_wrap(title.to_string(), desk::strong(13.0), TEXT);
    let s = painter.layout_no_wrap(sub.to_string(), desk::regular(12.0), MUTED);
    let size = vec2(
        t.size().x.max(s.size().x) + 24.0,
        t.size().y + s.size().y + 18.0,
    );
    let screen = ctx.content_rect();
    let mut min = pos + vec2(16.0, 18.0);
    if min.x + size.x > screen.right() - 8.0 {
        min.x = pos.x - size.x - 12.0;
    }
    if min.y + size.y > screen.bottom() - 8.0 {
        min.y = pos.y - size.y - 12.0;
    }
    let rect = Rect::from_min_size(min, size);
    desk::shadow(&painter, rect, 12.0, 18.0, 120);
    painter.rect_filled(rect, 12, desk::RAISED);
    let th = t.size().y;
    painter.galley(rect.min + vec2(12.0, 8.0), t, TEXT);
    painter.galley(rect.min + vec2(12.0, 10.0 + th), s, MUTED);
}

impl eframe::App for Studio {
    /// Everything that is not drawing. Also runs while the window is minimized, when
    /// `ui` does not.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        self.animating = false;
        self.retry_settings(now);
        self.poll_jobs();
        self.poll_agent(ctx);
        if self.cfg.scene.programs().needs().keys {
            self.live_keys = if self.demo {
                // Simulated typing on the demo keyboard.
                crate::inspector::demo_keys(chroma_core::now_ms())
                    .into_iter()
                    .map(|k| {
                        let [x, y] = chroma_core::keys::to_canvas(
                            &self.inventory.devices,
                            &self.cfg.scene,
                            [k.x, k.y],
                        );
                        chroma_core::KeyEvent { x, y, ..k }
                    })
                    .collect()
            } else {
                self.agent_link
                    .keys(&self.inventory.devices, &self.cfg.scene)
            };
        } else {
            self.live_keys.clear();
        }
        self.poll(now);
        // Paint mode belongs to the selected device and its inspector card.
        if let Some(paint) = &self.paint
            && (self.editor.open
                || self
                    .selected
                    .as_ref()
                    .is_none_or(|(d, _)| *d != paint.device))
        {
            self.paint = None;
        }
        if self.save.take_due(now) {
            self.persist();
        }
        if ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
            self.schedule_repaint(ctx, now);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let t = effect_time();
        let ctx = ui.ctx().clone();
        self.render_leds(t);
        self.top_bar(ui);
        self.override_banner(ui);
        self.inspector(ui, t);
        self.center(ui, t);
        self.library_drop(&ctx);
        self.drawers(&ctx);
        self.first_run(&ctx);
        self.show_toasts(&ctx, now);
        self.schedule_repaint(&ctx, now);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.demo && !self.quitting {
            if self.cfg.app.close_keeps_running {
                // Lights keep running in the engine; the tray says so once.
                if !self.cfg.app.close_hint_shown && chroma_core::ipc::agent_running() {
                    self.cfg.app.close_hint_shown = true;
                    self.save.touch(Instant::now());
                    let _ = chroma_core::ipc::signal(chroma_core::ipc::EVENT_AGENT_HINT);
                }
            } else {
                let _ = chroma_core::ipc::signal(chroma_core::ipc::EVENT_STOP);
                let _ = chroma_core::ipc::signal(chroma_core::ipc::EVENT_AGENT_QUIT);
            }
        }
        if self.save.take_pending() || self.cfg.revision == 0 {
            self.persist();
        }
    }
}

/// The studio's side of the tray agent: forwarded commands and quit requests.
pub struct AgentLink {
    commands: Option<chroma_core::bus::Channel>,
    input: Option<chroma_core::bus::Channel>,
    ring: Vec<chroma_core::KeyEvent>,
    status: Option<chroma_core::bus::Channel>,
    seq: u64,
    quit: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl AgentLink {
    fn open(ctx: &egui::Context, demo: bool) -> Self {
        let quit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut commands = None;
        if !demo {
            if let Err(e) = system::start_agent() {
                eprintln!("{e}");
            }
            commands = chroma_core::ipc::channel(chroma_core::ipc::COMMAND).ok();
            let (ctx, flag) = (ctx.clone(), quit.clone());
            let _ = std::thread::Builder::new()
                .name("agent-link".into())
                .spawn(move || {
                    use chroma_core::{bus::Event, ipc};
                    let (Ok(command), Ok(quit)) = (
                        Event::open(ipc::EVENT_COMMAND),
                        Event::open(ipc::EVENT_STUDIO_QUIT),
                    ) else {
                        return;
                    };
                    loop {
                        match Event::wait_any(&[&command, &quit], u32::MAX) {
                            Some(1) => {
                                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                                ctx.request_repaint();
                                return;
                            }
                            Some(_) => ctx.request_repaint(),
                            None => std::thread::sleep(Duration::from_millis(200)),
                        }
                    }
                });
        }
        // Commands sent before this studio opened were already applied by the agent.
        let mut link = Self {
            input: if demo {
                None
            } else {
                chroma_core::ipc::channel(chroma_core::ipc::INPUT).ok()
            },
            ring: Vec::new(),
            status: if demo {
                None
            } else {
                chroma_core::ipc::channel(chroma_core::ipc::AGENT).ok()
            },
            commands,
            seq: 0,
            quit,
        };
        if let Some(ch) = link.commands.as_mut() {
            let mut scratch = Vec::new();
            if let Some(msg) =
                chroma_core::ipc::peek_json::<chroma_core::CommandMsg>(ch, &mut scratch)
            {
                link.seq = msg.seq;
            }
            let _ = ch.read_new(&mut scratch);
        }
        link
    }
}

impl AgentLink {
    /// Recent key presses on the canvas (positions only, as the engine sees them).
    pub fn keys(
        &mut self,
        devices: &[chroma_core::DeviceInfo],
        scene: &chroma_core::Scene,
    ) -> Vec<chroma_core::KeyEvent> {
        let now = chroma_core::now_ms();
        if let Some(ch) = self.input.as_mut() {
            let mut scratch = Vec::new();
            if ch.read_new(&mut scratch).is_some()
                && let Some(ring) = chroma_core::ipc::KeyRing::decode(&scratch, now)
            {
                self.ring = ring.keys;
            }
        }
        self.ring
            .retain(|k| now.saturating_sub(k.at_ms) < chroma_core::effect::KEY_WINDOW_MS);
        self.ring
            .iter()
            .map(|k| {
                let [x, y] = chroma_core::keys::to_canvas(devices, scene, [k.x, k.y]);
                chroma_core::KeyEvent {
                    at_ms: k.at_ms,
                    x,
                    y,
                }
            })
            .collect()
    }

    /// What the tray agent last reported (refused hotkeys, capture, tray).
    pub fn agent_status(&mut self) -> Option<chroma_core::AgentStatus> {
        if !chroma_core::ipc::agent_running() {
            return None;
        }
        let mut scratch = Vec::new();
        chroma_core::ipc::peek_json(self.status.as_mut()?, &mut scratch)
    }
}

/// Starts the engine on a worker thread; the result arrives on the channel.
fn launch_in_background(ctx: egui::Context) -> std::sync::mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("launch-engine".into())
        .spawn(move || {
            let _ = tx.send(system::launch_engine());
            ctx.request_repaint();
        });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamparray_without_product_name_is_called_by_kind() {
        let extra = demo::extra_devices();
        let lamps = &extra[1];
        assert!(is_lamparray(lamps) && !is_lamparray(&extra[0]));
        assert_eq!(model_title(lamps), "Lighting device 1234:5678");
        assert_eq!(model_title(&extra[0]), "Razer Basilisk V3 Pro (wired)");
        assert!(extra[0].experimental && !lamps.experimental);
    }

    #[test]
    fn part_labels_use_the_shown_name() {
        let inv = demo::inventory();
        let mouse = &inv.devices[1];
        assert_eq!(
            part_label("Left hand", true, mouse, &mouse.parts[0]),
            "Left hand"
        );
        let board = &inv.devices[3];
        let header = &board.parts[3];
        assert_eq!(
            part_label(&board.name, false, board, header),
            "Aura B850-F · ARGB header 1"
        );
        assert_eq!(
            part_label("PC", true, board, header),
            "PC · ARGB header 1",
            "a user name replaces the model"
        );
    }
}
