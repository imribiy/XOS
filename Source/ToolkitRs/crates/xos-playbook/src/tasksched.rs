use anyhow::{anyhow, Result};
use windows::core::{Interface, BSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, ITaskService, TaskScheduler, TASK_ACTION_EXEC, TASK_CREATE_OR_UPDATE,
    TASK_LOGON_SERVICE_ACCOUNT, TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON,
};
use windows::Win32::System::Variant::VARIANT;

pub const TASK_PREFIX: &str = "XOS-PlaybookRun-";

pub fn task_name_for(stamp: &str) -> String {
    format!("{}{}", TASK_PREFIX, stamp)
}

struct ComScope(bool);

impl ComScope {
    fn new() -> ComScope {
        ComScope(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() })
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

unsafe fn connect() -> windows::core::Result<ITaskService> {
    let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
    let empty = VARIANT::default();
    service.Connect(&empty, &empty, &empty, &empty)?;
    Ok(service)
}

pub fn register_and_run(name: &str, exe: &str, arguments: &str, working_dir: &str) -> Result<()> {
    let _com = ComScope::new();
    unsafe {
        let run = || -> windows::core::Result<()> {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let def = service.NewTask(0)?;
            let principal = def.Principal()?;
            principal.SetUserId(&BSTR::from("SYSTEM"))?;
            principal.SetLogonType(TASK_LOGON_SERVICE_ACCOUNT)?;
            principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
            let settings = def.Settings()?;
            settings.SetDisallowStartIfOnBatteries(false.into())?;
            settings.SetStopIfGoingOnBatteries(false.into())?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;
            settings.SetStartWhenAvailable(true.into())?;
            settings.SetRunOnlyIfIdle(false.into())?;
            settings.SetHidden(true.into())?;
            settings.SetPriority(4)?;
            let actions = def.Actions()?;
            let action = actions.Create(TASK_ACTION_EXEC)?;
            let exec: IExecAction = action.cast()?;
            exec.SetPath(&BSTR::from(exe))?;
            exec.SetArguments(&BSTR::from(arguments))?;
            exec.SetWorkingDirectory(&BSTR::from(working_dir))?;
            let empty = VARIANT::default();
            let user = VARIANT::from(BSTR::from("SYSTEM"));
            let registered = folder.RegisterTaskDefinition(
                &BSTR::from(name),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &user,
                &empty,
                TASK_LOGON_SERVICE_ACCOUNT,
                &empty,
            )?;
            registered.Run(&empty)?;
            Ok(())
        };
        run().map_err(|e| anyhow!("Task Scheduler: {}", e.message().trim_end()))
    }
}

pub fn register_at_logon(name: &str, exe: &str, arguments: &str, working_dir: &str, user_id: &str, delay: &str) -> Result<()> {
    let _com = ComScope::new();
    unsafe {
        let run = || -> windows::core::Result<()> {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let def = service.NewTask(0)?;
            let principal = def.Principal()?;
            principal.SetUserId(&BSTR::from("SYSTEM"))?;
            principal.SetLogonType(TASK_LOGON_SERVICE_ACCOUNT)?;
            principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
            let settings = def.Settings()?;
            settings.SetDisallowStartIfOnBatteries(false.into())?;
            settings.SetStopIfGoingOnBatteries(false.into())?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT1H"))?;
            settings.SetStartWhenAvailable(true.into())?;
            settings.SetRunOnlyIfIdle(false.into())?;
            settings.SetHidden(true.into())?;
            settings.SetPriority(4)?;
            let trigger = def.Triggers()?.Create(TASK_TRIGGER_LOGON)?;
            let logon: ILogonTrigger = trigger.cast()?;
            logon.SetUserId(&BSTR::from(user_id))?;
            logon.SetDelay(&BSTR::from(delay))?;
            logon.SetEnabled(true.into())?;
            let action = def.Actions()?.Create(TASK_ACTION_EXEC)?;
            let exec: IExecAction = action.cast()?;
            exec.SetPath(&BSTR::from(exe))?;
            exec.SetArguments(&BSTR::from(arguments))?;
            exec.SetWorkingDirectory(&BSTR::from(working_dir))?;
            let empty = VARIANT::default();
            let user = VARIANT::from(BSTR::from("SYSTEM"));
            folder.RegisterTaskDefinition(
                &BSTR::from(name),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &user,
                &empty,
                TASK_LOGON_SERVICE_ACCOUNT,
                &empty,
            )?;
            Ok(())
        };
        run().map_err(|e| anyhow!("Task Scheduler: {}", e.message().trim_end()))
    }
}

pub fn delete_task(name: &str) -> Result<()> {
    let _com = ComScope::new();
    unsafe {
        let run = || -> windows::core::Result<()> {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            match folder.DeleteTask(&BSTR::from(name), 0) {
                Ok(()) => Ok(()),
                Err(e) if (e.code().0 as u32) == 0x8007_0002 => Ok(()),
                Err(e) => Err(e),
            }
        };
        run().map_err(|e| anyhow!("Task Scheduler: {}", e.message().trim_end()))
    }
}

pub const CPU_SERVICE_TASK: &str = "XOS CPU Service";

pub fn run_task_if_exists(name: &str) -> Result<bool> {
    let _com = ComScope::new();
    unsafe {
        let run = || -> windows::core::Result<bool> {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let task = match folder.GetTask(&BSTR::from(name)) {
                Ok(t) => t,
                Err(e) if (e.code().0 as u32) == 0x8007_0002 || (e.code().0 as u32) == 0x8007_0003 => {
                    return Ok(false)
                }
                Err(e) => return Err(e),
            };
            let empty = VARIANT::default();
            task.Run(&empty)?;
            Ok(true)
        };
        run().map_err(|e| anyhow!("Task Scheduler: {}", e.message().trim_end()))
    }
}

pub fn stale_task_names() -> Vec<String> {
    let _com = ComScope::new();
    let mut out = Vec::new();
    unsafe {
        let run = || -> windows::core::Result<Vec<String>> {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let tasks = folder.GetTasks(1)?;
            let count = tasks.Count()?;
            let mut names = Vec::new();
            for i in 1..=count {
                if let Ok(t) = tasks.get_Item(&VARIANT::from(i)) {
                    if let Ok(n) = t.Name() {
                        let n = n.to_string();
                        if n.starts_with(TASK_PREFIX) {
                            names.push(n);
                        }
                    }
                }
            }
            Ok(names)
        };
        if let Ok(n) = run() {
            out = n;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_carry_the_prefix() {
        assert_eq!(task_name_for("20261126-101010"), "XOS-PlaybookRun-20261126-101010");
    }
}
