use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Locate_DevNodeW, CM_Reenumerate_DevNode, CM_Set_DevNode_Registry_PropertyW,
    CM_DRP_CONFIGFLAGS, CM_LOCATE_DEVNODE_FLAGS, CM_LOCATE_DEVNODE_PHANTOM, CM_REENUMERATE_FLAGS,
    CONFIGFLAG_DISABLED,
};

use crate::elevation::run_as_ti;
use crate::misc::get_windows_build_number;
use crate::process::{run_cmd_opts, run_cmd_timeout, CmdOptions};
use crate::reg::reg_get_dword;
use crate::util::{encode_command, escape_powershell_literal};
use xos_core::log;

const DEVICE_NEEDS_RESTART_EXIT_CODES: [i32; 2] = [1167, 50];

pub fn set_pnp_devices(enable: bool, filter_expr: &str, rescan_on_enable: bool) -> bool {
    let verb = if enable { "Enable" } else { "Disable" };
    let mut rescan = String::new();
    if enable && rescan_on_enable {
        if get_windows_build_number() >= 19041 {
            rescan = "& pnputil.exe /scan-devices | Out-Null; ".to_string();
        } else {
            rescan_pnp_device_tree();
        }
    }
    let wrong_state = if enable {
        "$_.ConfigManagerErrorCode -eq 22"
    } else {
        "$_.ConfigManagerErrorCode -ne 22"
    };
    let script = format!(
        "$ErrorActionPreference='Stop';{rescan}\
$devices=@(Get-PnpDevice -PresentOnly -ErrorAction Stop | Where-Object {{{filter_expr}}});\
foreach($device in $devices){{try{{$device | {verb}-PnpDevice -Confirm:$false -ErrorAction Stop | Out-Null}}catch{{}}}};\
$remaining=@(Get-PnpDevice -PresentOnly -ErrorAction Stop | Where-Object {{{filter_expr}}} | Where-Object {{{wrong_state}}});\
if($remaining.Count -gt 0){{exit 1}}"
    );
    run_as_ti(
        "powershell.exe",
        &format!(
            "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -EncodedCommand {}",
            encode_command(&script)
        ),
    )
}

pub fn enable_device(instance_id: &str, allow_missing_device: bool) -> bool {
    if device_marked_disabled(instance_id) && !device_present(instance_id) {
        return clear_device_disabled_mark(instance_id);
    }
    let started = start_device(instance_id, allow_missing_device);
    if device_marked_disabled(instance_id) {
        return clear_device_disabled_mark(instance_id);
    }
    started
}

pub fn device_marked_disabled(instance_id: &str) -> bool {
    config_flags_disabled(device_config_flags(instance_id))
}

fn config_flags_disabled(flags: Option<i32>) -> bool {
    flags.is_some_and(|f| f as u32 & CONFIGFLAG_DISABLED.0 != 0)
}

fn device_config_flags(instance_id: &str) -> Option<i32> {
    reg_get_dword(
        &format!(r"HKLM\SYSTEM\CurrentControlSet\Enum\{instance_id}"),
        "ConfigFlags",
    )
}

fn locate_device(instance_id: &str, flags: CM_LOCATE_DEVNODE_FLAGS) -> Result<u32, u32> {
    let id: Vec<u16> = instance_id.encode_utf16().chain(Some(0)).collect();
    let mut node: u32 = 0;
    let status = unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), flags) }.0;
    if status == 0 {
        Ok(node)
    } else {
        Err(status)
    }
}

fn device_present(instance_id: &str) -> bool {
    locate_device(instance_id, CM_LOCATE_DEVNODE_FLAGS(0)).is_ok()
}

fn clear_device_disabled_mark(instance_id: &str) -> bool {
    let Some(flags) = device_config_flags(instance_id) else {
        return false;
    };
    let cleared = (flags as u32 & !CONFIGFLAG_DISABLED.0).to_le_bytes();
    let status = match locate_device(instance_id, CM_LOCATE_DEVNODE_PHANTOM) {
        Ok(node) => {
            unsafe {
                CM_Set_DevNode_Registry_PropertyW(
                    node,
                    CM_DRP_CONFIGFLAGS,
                    Some(cleared.as_ptr().cast()),
                    cleared.len() as u32,
                    0,
                )
            }
            .0
        }
        Err(status) => status,
    };
    let ok = status == 0 && !device_marked_disabled(instance_id);
    log::log(&if ok {
        format!("[PnP] {instance_id}: not running now, its disabled mark was cleared; it starts after the restart.")
    } else {
        format!(
            "[PnP] {instance_id}: its disabled mark could not be cleared (CONFIGRET 0x{status:X})."
        )
    });
    ok
}

fn start_device(instance_id: &str, allow_missing_device: bool) -> bool {
    if get_windows_build_number() >= 19041 {
        return run_cmd_opts(
            "pnputil.exe",
            &format!("/enable-device \"{instance_id}\""),
            &CmdOptions {
                allow_restart_required: true,
                accepted_exit_codes: if allow_missing_device {
                    &DEVICE_NEEDS_RESTART_EXIT_CODES
                } else {
                    &[]
                },
                ..Default::default()
            },
        );
    }
    set_pnp_device_legacy(instance_id, true)
}

pub fn disable_device(instance_id: &str, allow_missing_device: bool) -> bool {
    if get_windows_build_number() >= 19041 {
        return run_cmd_opts(
            "pnputil.exe",
            &format!("/disable-device \"{instance_id}\""),
            &CmdOptions {
                allow_restart_required: true,
                accepted_exit_codes: if allow_missing_device {
                    &DEVICE_NEEDS_RESTART_EXIT_CODES
                } else {
                    &[]
                },
                ..Default::default()
            },
        );
    }
    set_pnp_device_legacy(instance_id, false)
}

fn set_pnp_device_legacy(instance_id: &str, enable: bool) -> bool {
    if instance_id.trim().is_empty() {
        return false;
    }
    let verb = if enable { "Enable" } else { "Disable" };
    let script = format!(
        "$ErrorActionPreference='Stop';$id='{}';$d=Get-PnpDevice -ErrorAction Stop|Where-Object{{$_.InstanceId -eq $id}};if($null -eq $d){{exit 1}};$d|{verb}-PnpDevice -Confirm:$false -ErrorAction Stop",
        escape_powershell_literal(instance_id)
    );
    run_cmd_timeout(
        "powershell.exe",
        &format!(
            "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
            encode_command(&script)
        ),
        60000,
    )
}

fn rescan_pnp_device_tree() {
    let mut root: u32 = 0;
    let mut status =
        unsafe { CM_Locate_DevNodeW(&mut root, PCWSTR::null(), CM_LOCATE_DEVNODE_FLAGS(0)) }.0;
    if status == 0 {
        status = unsafe { CM_Reenumerate_DevNode(root, CM_REENUMERATE_FLAGS(0)) }.0;
    }
    if status != 0 {
        log::log(&format!(
            "[PnP] Device-tree rescan failed with CONFIGRET 0x{status:X}."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_disabled_bit_marks_a_device_disabled() {
        assert!(config_flags_disabled(Some(1)));
        assert!(config_flags_disabled(Some(0x21)));
        assert!(!config_flags_disabled(Some(0)));
        assert!(!config_flags_disabled(Some(0x20)));
        assert!(!config_flags_disabled(None));
    }

    #[test]
    fn a_device_that_does_not_exist_is_neither_present_nor_marked() {
        let id = r"ROOT\XOS_NO_SUCH_DEVICE\0000";
        assert!(!device_present(id));
        assert!(!device_marked_disabled(id));
    }
}
