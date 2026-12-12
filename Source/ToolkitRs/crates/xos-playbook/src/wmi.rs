use anyhow::{anyhow, Result};
use windows::core::{BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_EMPTY, VT_NULL};
use windows::Win32::System::Wmi::{
    IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

pub fn query(namespace: &str, wql: &str, props: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
    let mut rows = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let services = locator.ConnectServer(
            &BSTR::from(namespace),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        let enumerator = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        loop {
            let mut objects = [None];
            let mut returned = 0u32;
            let hr = enumerator.Next(WBEM_INFINITE, &mut objects, &mut returned);
            if hr.is_err() {
                return Err(anyhow!("WMI enumeration failed ({:#X})", hr.0));
            }
            if returned == 0 {
                break;
            }
            let Some(object) = objects[0].take() else {
                break;
            };
            let mut row = Vec::new();
            for prop in props {
                let name: Vec<u16> = prop.encode_utf16().chain(Some(0)).collect();
                let mut value = VARIANT::default();
                let got = object.Get(PCWSTR(name.as_ptr()), 0, &mut value, None, None);
                row.push(if got.is_ok() { variant_text(&value) } else { None });
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

unsafe fn variant_text(value: &VARIANT) -> Option<String> {
    let inner = &value.Anonymous.Anonymous;
    let vt = inner.vt;
    if vt == VT_EMPTY || vt == VT_NULL {
        return None;
    }
    if vt == VT_BOOL {
        return Some(if inner.Anonymous.boolVal.as_bool() { "True" } else { "False" }.to_string());
    }
    BSTR::try_from(value).ok().map(|b| b.to_string())
}
