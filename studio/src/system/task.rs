//! The "OpenChroma Engine" sign-in task, through the Task Scheduler COM API. The task
//! XML goes to the scheduler as a string, never through a file another process could
//! swap before an elevated registration reads it.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::BSTR;

const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;
/// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND): no such task.
const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

/// COM for the current thread: joins the MTA, or uses the apartment the thread
/// already has (the UI thread is an STA).
pub(super) struct Com(bool);

impl Com {
    pub(super) fn enter() -> Result<Self, String> {
        // SAFETY: balanced by Drop when this call initialised COM.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Com(true))
        } else if hr.0 == RPC_E_CHANGED_MODE {
            Ok(Com(false))
        } else {
            Err(format!("COM: {}", hr.message()))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

fn root() -> Result<(Com, ITaskFolder), String> {
    let com = Com::enter()?;
    // SAFETY: plain COM calls on interfaces owned by this function.
    let folder = unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Task Scheduler: {}", e.message()))?;
        let none = VARIANT::default();
        service
            .Connect(&none, &none, &none, &none)
            .map_err(|e| format!("Task Scheduler: {}", e.message()))?;
        service
            .GetFolder(&BSTR::from("\\"))
            .map_err(|e| format!("Task Scheduler: {}", e.message()))?
    };
    Ok((com, folder))
}

pub fn exists(name: &str) -> bool {
    let Ok((_com, folder)) = root() else {
        return false;
    };
    // SAFETY: COM call on a live folder interface.
    unsafe { folder.GetTask(&BSTR::from(name)) }.is_ok()
}

/// The task's definition, to see where an older copy pointed it.
pub fn xml(name: &str) -> Option<String> {
    let (_com, folder) = root().ok()?;
    // SAFETY: COM calls on live interfaces.
    unsafe { folder.GetTask(&BSTR::from(name)).and_then(|t| t.Xml()) }
        .ok()
        .map(|x| x.to_string())
}

/// Starts the task now. Returns false if it does not exist or could not start.
pub fn run(name: &str) -> bool {
    let Ok((_com, folder)) = root() else {
        return false;
    };
    // SAFETY: COM calls on live interfaces.
    unsafe {
        folder
            .GetTask(&BSTR::from(name))
            .and_then(|task| task.Run(&VARIANT::default()))
            .is_ok()
    }
}

/// Creates or replaces the task from its XML (needs administrator rights).
pub fn register(name: &str, xml: &str) -> Result<(), String> {
    let (_com, folder) = root()?;
    let none = VARIANT::default();
    // SAFETY: COM call on a live folder interface; strings are owned BSTRs.
    unsafe {
        folder.RegisterTask(
            &BSTR::from(name),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &none,
            &none,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &none,
        )
    }
    .map(|_| ())
    .map_err(|e| e.message())
}

/// Deletes the task (needs administrator rights). A missing task counts as deleted.
pub fn delete(name: &str) -> Result<(), String> {
    let (_com, folder) = root()?;
    // SAFETY: COM call on a live folder interface.
    match unsafe { folder.DeleteTask(&BSTR::from(name), 0) } {
        Ok(()) => Ok(()),
        Err(e) if e.code().0 == NOT_FOUND => Ok(()),
        Err(e) => Err(e.message()),
    }
}
