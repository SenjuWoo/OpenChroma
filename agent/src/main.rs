//! OpenChroma agent (ADR-015): the tray icon, hotkeys, automation and key capture, in
//! a small unprivileged process. Raw Win32, one hidden window, one message loop; no
//! network code.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod automation;
mod commands;
mod keys;
mod menu;
mod tray;

use chroma_core::{
    AgentStatus, Command, Config, Hotkeys, NeedsMsg, Override,
    brand::Look,
    bus::{Channel, Event, Instance},
    ipc,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    process::Command as Process,
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{
            CallNtPowerInformation, ES_DISPLAY_REQUIRED, POWERBROADCAST_SETTING,
            RegisterPowerSettingNotification, SystemExecutionState,
        },
        RemoteDesktop::WTSRegisterSessionNotification,
        SystemInformation::GetTickCount,
        SystemServices::GUID_CONSOLE_DISPLAY_STATE,
        Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::{
            GetLastInputInfo, LASTINPUTINFO, RegisterHotKey, UnregisterHotKey,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            EVENT_SYSTEM_FOREGROUND, GetWindowThreadProcessId, KillTimer, MSG,
            MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT,
            RegisterClassW, RegisterWindowMessageW, SetTimer, TranslateMessage,
            WINEVENT_OUTOFCONTEXT, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_INPUT, WM_QUIT,
            WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;
const TIMER: usize = 1;
const STUDIO_EXE: &str = "OpenChroma.exe";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

struct Agent {
    hwnd: HWND,
    home: PathBuf,
    home_arg: Option<String>,
    tray: tray::Tray,
    sender: commands::Sender,
    capture: keys::Capture,
    cfg: Config,
    cfg_stamp: Option<SystemTime>,
    needs: NeedsMsg,
    needs_ch: Channel,
    session: automation::State,
    override_ch: Channel,
    override_ev: Event,
    published: Option<Override>,
    hotkeys: Hotkeys,
    bound: Vec<(i32, Command)>,
    failed: Vec<String>,
    status_ch: Channel,
    status: AgentStatus,
    engine_alive: bool,
    scratch: Vec<u8>,
    last_tick: Instant,
    /// When a program last kept the display on.
    display_held: Option<Instant>,
    hotkeys_tried: Instant,
}

/// How often shortcuts another program had taken are tried again.
const HOTKEY_RETRY: Duration = Duration::from_secs(30);

thread_local!(static AGENT: RefCell<Option<Agent>> = const { RefCell::new(None) });

fn with_agent<R>(f: impl FnOnce(&mut Agent) -> R) -> Option<R> {
    AGENT.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Agent {
    fn new(hwnd: HWND, home: PathBuf, home_arg: Option<String>) -> std::io::Result<Self> {
        Ok(Self {
            hwnd,
            home,
            home_arg,
            tray: tray::Tray::new(hwnd),
            sender: commands::Sender::open()?,
            capture: keys::Capture::open()?,
            cfg: Config::default(),
            cfg_stamp: None,
            needs: NeedsMsg::default(),
            needs_ch: ipc::channel(ipc::NEEDS)?,
            session: automation::State::default(),
            override_ch: ipc::channel(ipc::OVERRIDE)?,
            override_ev: Event::open(ipc::EVENT_OVERRIDE)?,
            published: None,
            hotkeys: Hotkeys::default(),
            bound: Vec::new(),
            failed: Vec::new(),
            status_ch: ipc::channel(ipc::AGENT)?,
            status: AgentStatus::default(),
            engine_alive: false,
            scratch: Vec::with_capacity(4096),
            last_tick: Instant::now(),
            display_held: None,
            hotkeys_tried: Instant::now(),
        })
    }

    fn settings_path(&self) -> PathBuf {
        self.home.join("settings.json")
    }

    /// Re-reads settings when the file changed (the studio or this agent saved).
    fn reload(&mut self, force: bool) {
        let stamp = std::fs::metadata(self.settings_path())
            .and_then(|m| m.modified())
            .ok();
        if !force && stamp == self.cfg_stamp {
            return;
        }
        if let Ok(cfg) = chroma_core::storage::load_from(&self.home) {
            self.cfg = cfg;
            self.cfg_stamp = stamp;
        }
        if self.cfg.app.hotkeys != self.hotkeys {
            self.bind_hotkeys();
        }
    }

    fn bind_hotkeys(&mut self) {
        self.hotkeys_tried = Instant::now();
        for (id, _) in self.bound.drain(..) {
            unsafe { UnregisterHotKey(self.hwnd, id) };
        }
        self.failed.clear();
        let h = self.cfg.app.hotkeys.clone();
        let wanted = [
            (&h.lighting, Command::ToggleLighting, "Lighting on/off"),
            (&h.next_profile, Command::NextProfile, "Next profile"),
            (
                &h.previous_profile,
                Command::PreviousProfile,
                "Previous profile",
            ),
            (&h.brighter, Command::Brightness(0.1), "Brighter"),
            (&h.dimmer, Command::Brightness(-0.1), "Dimmer"),
        ];
        for (i, (text, command, name)) in wanted.into_iter().enumerate() {
            if text.trim().is_empty() {
                continue;
            }
            let id = i as i32 + 1;
            match chroma_core::keys::hotkey(text) {
                Some((mods, vk)) if unsafe { RegisterHotKey(self.hwnd, id, mods, vk) } != 0 => {
                    self.bound.push((id, command));
                }
                Some(_) => self
                    .failed
                    .push(format!("{name}: {text} is used by another program")),
                None => self
                    .failed
                    .push(format!("{name}: {text} is not a valid shortcut")),
            }
        }
        self.hotkeys = h;
    }

    fn look(&self) -> (Look, String) {
        if !self.engine_alive {
            (
                Look::Offline,
                "OpenChroma: lighting engine not running".into(),
            )
        } else if !self.cfg.enabled {
            (Look::Off, "OpenChroma: lighting off".into())
        } else {
            let profile = if self.cfg.profiles.len() > 1 {
                format!(" ({})", self.cfg.active_profile)
            } else {
                String::new()
            };
            (Look::On, format!("OpenChroma: lighting on{profile}"))
        }
    }

    fn refresh_tray(&mut self, force: bool) {
        if self.cfg.app.tray_icon {
            let (look, tip) = self.look();
            self.tray.show(look, &tip, force);
        } else {
            self.tray.hide();
        }
    }

    /// Once a second, and after anything that may change state.
    fn tick(&mut self) {
        self.last_tick = Instant::now();
        self.reload(false);
        if !self.failed.is_empty() && self.hotkeys_tried.elapsed() >= HOTKEY_RETRY {
            self.bind_hotkeys();
        }
        self.engine_alive = ipc::engine_running();
        self.refresh_tray(false);
        if self.cfg.app.idle_minutes > 0 && display_held_on() {
            self.display_held = Some(self.last_tick);
        }
        self.session.idle_secs = automation::idle_secs(
            input_idle_secs(),
            self.display_held.map(|at| at.elapsed().as_secs()),
        );
        self.update_override();
        self.update_capture();
        self.publish_status();
    }

    fn update_capture(&mut self) {
        let wanted = keys::wanted(self.needs.keys, self.cfg.enabled, self.engine_alive);
        self.capture.set(self.hwnd, wanted);
    }

    fn on_needs(&mut self) {
        if let Some(needs) = ipc::peek_json::<NeedsMsg>(&self.needs_ch, &mut self.scratch) {
            self.needs = needs;
        }
        self.update_capture();
        self.publish_status();
    }

    fn update_override(&mut self) {
        let mut next = automation::resolve(&self.session, &self.cfg);
        let same = self.published.as_ref().is_some_and(|p| {
            p.reason == next.reason
                && p.enabled == next.enabled
                && p.dim == next.dim
                && p.look == next.look
        });
        if same {
            return;
        }
        next.revision = self.published.as_ref().map_or(1, |p| p.revision + 1);
        if ipc::send_json(&mut self.override_ch, &next, &mut self.scratch).is_ok() {
            self.override_ev.set();
            self.published = Some(next);
        }
    }

    fn publish_status(&mut self) {
        let status = AgentStatus {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            failed_hotkeys: self.failed.clone(),
            capture: self.capture.registered(),
            tray: self.tray.shown(),
        };
        if status != self.status
            && ipc::send_json(&mut self.status_ch, &status, &mut self.scratch).is_ok()
        {
            self.status = status;
        }
    }

    fn run_command(&mut self, command: Command) {
        match self.sender.run(&self.home, command) {
            Ok(Some(cfg)) => {
                self.cfg = cfg;
                self.cfg_stamp = std::fs::metadata(self.settings_path())
                    .and_then(|m| m.modified())
                    .ok();
            }
            Ok(None) => {}
            Err(e) => self
                .tray
                .balloon("OpenChroma", &format!("Couldn't save: {e}")),
        }
        self.refresh_tray(false);
        self.update_capture();
    }

    fn sibling(&self, args: &[&str]) -> std::io::Result<()> {
        let exe = std::env::current_exe()?.with_file_name(STUDIO_EXE);
        let mut cmd = Process::new(exe);
        if let Some(home) = &self.home_arg {
            cmd.args(["--home", home]);
        }
        cmd.args(args).spawn().map(drop)
    }

    fn menu_choice(&mut self, id: u32) {
        match id {
            menu::OPEN => self.open_studio(),
            menu::LIGHTING => self.run_command(Command::SetLighting(!self.cfg.enabled)),
            menu::PAUSE => {
                self.run_command(Command::PauseAutomation(!self.cfg.app.automation_paused));
                self.update_override();
            }
            menu::START_ENGINE => {
                if self.sibling(&["--start-engine"]).is_err() {
                    self.tray
                        .balloon("OpenChroma", "Couldn't start the lighting engine.");
                }
            }
            menu::QUIT => quit_all(self.hwnd),
            id => {
                if let Some(profile) = menu::profile_for(&self.cfg, id) {
                    self.run_command(Command::Profile(profile));
                }
            }
        }
    }

    fn open_studio(&self) {
        if self.sibling(&[]).is_err() {
            self.tray.balloon("OpenChroma", "Couldn't open OpenChroma.");
        }
    }

    fn on_foreground(&mut self, hwnd: HWND) {
        let exe = process_file_name(hwnd);
        if exe != self.session.foreground {
            self.session.foreground = exe;
            self.update_override();
        }
    }
}

/// Seconds since the last keyboard or mouse input in this session.
fn input_idle_secs() -> u64 {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return 0;
    }
    u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime)) / 1000
}

/// Whether any program currently asks Windows to keep the display on. The flags are the
/// system-wide sum of all requests; which program asked is neither known nor needed.
fn display_held_on() -> bool {
    let mut state = 0u32;
    // SAFETY: the output buffer is one u32, as SystemExecutionState expects.
    let status = unsafe {
        CallNtPowerInformation(
            SystemExecutionState,
            std::ptr::null(),
            0,
            (&mut state as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    status == 0 && state & ES_DISPLAY_REQUIRED != 0
}

/// Lowercase file name of the process owning `hwnd`. Never logged or stored.
fn process_file_name(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
    };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some(automation::file_name(&path).to_ascii_lowercase())
}

fn same_guid(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// Stops the engine and an open studio, then ends the agent.
fn quit_all(hwnd: HWND) {
    let _ = ipc::signal(ipc::EVENT_STOP);
    let _ = ipc::signal(ipc::EVENT_STUDIO_QUIT);
    unsafe { DestroyWindow(hwnd) };
}

static mut TASKBAR_CREATED: u32 = 0;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar = unsafe { TASKBAR_CREATED };
    match msg {
        tray::CALLBACK => {
            let event = (lparam as u32) & 0xFFFF;
            match event {
                WM_CONTEXTMENU => {
                    // The popup runs a modal loop that re-enters this procedure, so the
                    // agent is not borrowed while it is open.
                    let items = with_agent(|a| {
                        a.reload(false);
                        a.engine_alive = ipc::engine_running();
                        menu::build(&a.cfg, a.engine_alive)
                    });
                    if let Some(items) = items {
                        let id = tray::popup(hwnd, &items);
                        if id != 0 {
                            with_agent(|a| a.menu_choice(id));
                        }
                    }
                }
                NIN_SELECT | NIN_KEYSELECT => {
                    with_agent(|a| a.open_studio());
                }
                _ => {}
            }
            0
        }
        WM_HOTKEY => {
            with_agent(|a| {
                let command = a
                    .bound
                    .iter()
                    .find(|(id, _)| *id as usize == wparam)
                    .map(|(_, c)| c.clone());
                if let Some(command) = command {
                    a.run_command(command);
                }
            });
            0
        }
        WM_INPUT => {
            with_agent(|a| a.capture.on_input(lparam));
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER => {
            with_agent(Agent::tick);
            0
        }
        WM_WTSSESSION_CHANGE => {
            with_agent(|a| {
                match wparam {
                    WTS_SESSION_LOCK => {
                        a.session.locked = true;
                        a.capture.forget_held();
                    }
                    WTS_SESSION_UNLOCK => a.session.locked = false,
                    _ => return,
                }
                a.update_override();
            });
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_POWERSETTINGCHANGE && lparam != 0 {
                let setting = unsafe { &*(lparam as *const POWERBROADCAST_SETTING) };
                if same_guid(&setting.PowerSetting, &GUID_CONSOLE_DISPLAY_STATE)
                    && setting.DataLength >= 1
                {
                    let off = setting.Data[0] == 0;
                    with_agent(|a| {
                        a.session.display_off = off;
                        a.update_override();
                    });
                }
            }
            1
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        m if m == taskbar && m != 0 => {
            with_agent(|a| a.refresh_tray(true));
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if !hwnd.is_null() {
        with_agent(|a| a.on_foreground(hwnd));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home_arg = args
        .iter()
        .position(|a| a == "--home")
        .and_then(|i| args.get(i + 1))
        .cloned();
    if let Some(home) = &home_arg {
        chroma_core::set_home(PathBuf::from(home));
    }
    let Ok(_instance) = Instance::acquire(ipc::ROLE_AGENT) else {
        return;
    };
    std::process::exit(run(chroma_core::home(), home_arg));
}

fn run(home: PathBuf, home_arg: Option<String>) -> i32 {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let class = wide("OpenChromaAgent");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return 1;
    }
    unsafe { TASKBAR_CREATED = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    let title = wide("OpenChroma Agent");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return 1;
    }
    let (quit, needs, hint) = match (
        Event::open(ipc::EVENT_AGENT_QUIT),
        Event::open(ipc::EVENT_NEEDS),
        Event::open(ipc::EVENT_AGENT_HINT),
    ) {
        (Ok(q), Ok(n), Ok(h)) => (q, n, h),
        _ => return 1,
    };
    let mut agent = match Agent::new(hwnd, home, home_arg) {
        Ok(agent) => agent,
        Err(_) => return 1,
    };
    agent.reload(true);
    agent.engine_alive = ipc::engine_running();
    agent.refresh_tray(true);
    agent.on_needs();
    AGENT.with(|a| *a.borrow_mut() = Some(agent));

    unsafe {
        WTSRegisterSessionNotification(hwnd, 0);
        RegisterPowerSettingNotification(hwnd as HANDLE, &GUID_CONSOLE_DISPLAY_STATE, 0);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        SetTimer(hwnd, TIMER, 1000, None);
    }
    with_agent(Agent::tick);

    let handles = [quit.raw(), needs.raw(), hint.raw()];
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let woke = unsafe {
            MsgWaitForMultipleObjects(
                handles.len() as u32,
                handles.as_ptr(),
                0,
                u32::MAX,
                QS_ALLINPUT,
            )
        };
        match woke.wrapping_sub(WAIT_OBJECT_0) {
            0 => unsafe {
                DestroyWindow(hwnd);
            },
            1 => {
                with_agent(Agent::on_needs);
            }
            2 => {
                with_agent(|a| {
                    a.tray.balloon(
                        "OpenChroma is still running",
                        "Your lights stay on. Open OpenChroma or quit from this icon.",
                    )
                });
            }
            _ => {}
        }
        while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if msg.message == WM_QUIT {
                unsafe { KillTimer(hwnd, TIMER) };
                AGENT.with(|a| a.borrow_mut().take());
                return 0;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // Keep the one-second tick even when messages arrive continuously.
        if with_agent(|a| a.last_tick.elapsed() >= Duration::from_secs(2)).unwrap_or(false) {
            with_agent(Agent::tick);
        }
    }
}

#[cfg(test)]
mod tests {
    /// `cargo test -p chroma-agent -- --ignored live_display --nocapture`
    #[test]
    #[ignore = "reads the live system"]
    fn live_display_request_is_seen() {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
        };
        println!("before: {}", super::display_held_on());
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
        assert!(super::display_held_on());
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        println!("after: {}", super::display_held_on());
    }
}
