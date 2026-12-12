use std::ffi::c_void;

#[link(name = "offreg", kind = "raw-dylib")]
unsafe extern "system" {
    fn ORCreateHive(h: *mut *mut c_void) -> u32;
    fn ORCreateKey(k: *mut c_void, sub: *const u16, class: *const u16, opts: u32, sd: *const c_void, out: *mut *mut c_void, disp: *mut u32) -> u32;
    fn ORSetValue(k: *mut c_void, name: *const u16, kind: u32, data: *const u8, len: u32) -> u32;
    fn OROpenHive(path: *const u16, h: *mut *mut c_void) -> u32;
    fn OROpenKey(k: *mut c_void, sub: *const u16, out: *mut *mut c_void) -> u32;
    fn ORGetValue(k: *mut c_void, sub: *const u16, name: *const u16, kind: *mut u32, data: *mut c_void, len: *mut u32) -> u32;
    fn ORCloseKey(k: *mut c_void) -> u32;
    fn ORSaveHive(h: *mut c_void, path: *const u16, major: u32, minor: u32) -> u32;
    fn ORCloseHive(h: *mut c_void) -> u32;
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn key(h: *mut c_void, sub: &str) -> *mut c_void {
    let mut parent = h;
    for (i, part) in sub.split('\\').enumerate() {
        let mut k = std::ptr::null_mut();
        let mut d = 0;
        assert_eq!(ORCreateKey(parent, w(part).as_ptr(), std::ptr::null(), 0, std::ptr::null(), &mut k, &mut d), 0, "{sub}");
        if i > 0 {
            ORCloseKey(parent);
        }
        parent = k;
    }
    parent
}

unsafe fn set(k: *mut c_void, name: &str, v: u32) {
    assert_eq!(ORSetValue(k, w(name).as_ptr(), 4, v.to_le_bytes().as_ptr(), 4), 0);
}

fn main() {
    let dir = std::env::temp_dir().join(format!("xos-defender-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hive_file = dir.join("SYSTEM");
    unsafe {
        let mut h = std::ptr::null_mut();
        assert_eq!(ORCreateHive(&mut h), 0);
        let s = key(h, "Select");
        set(s, "Current", 2);
        ORCloseKey(s);
        for svc in ["WinDefend", "WdFilter", "WdBoot", "WdNisDrv", "WdNisSvc"] {
            let k = key(h, &format!("ControlSet002\\Services\\{svc}"));
            set(k, "Start", 2);
            ORCloseKey(k);
            let k = key(h, &format!("ControlSet001\\Services\\{svc}"));
            set(k, "Start", 2);
            ORCloseKey(k);
        }
        assert_eq!(ORSaveHive(h, w(&hive_file.to_string_lossy()).as_ptr(), 10, 0), 0);
        ORCloseHive(h);
    }
    std::fs::write(dir.join("SYSTEM.LOG1"), b"stale").unwrap();
    let ctx = xos_isobuild::job::Ctx::detached();
    let n = xos_isobuild::defender::offline::disable(&ctx, &hive_file).expect("offline disable");
    assert_eq!(n, 5);
    assert!(!dir.join("SYSTEM.LOG1").exists());
    assert!(!dir.join("SYSTEM.xosnew").exists() && !dir.join("SYSTEM.xosold").exists());
    unsafe {
        let mut h = std::ptr::null_mut();
        assert_eq!(OROpenHive(w(&hive_file.to_string_lossy()).as_ptr(), &mut h), 0);
        for (set_name, want) in [("ControlSet002", 4u32), ("ControlSet001", 2u32)] {
            let mut k = std::ptr::null_mut();
            assert_eq!(OROpenKey(h, w(&format!("{set_name}\\Services\\WinDefend")).as_ptr(), &mut k), 0);
            let (mut kind, mut v, mut len) = (0u32, 0u32, 4u32);
            assert_eq!(ORGetValue(k, std::ptr::null(), w("Start").as_ptr(), &mut kind, &mut v as *mut u32 as *mut c_void, &mut len), 0);
            assert_eq!(v, want, "{set_name}");
            ORCloseKey(k);
        }
        ORCloseHive(h);
    }
    for line in ctx.log_since(0).0 {
        println!("{line}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("OK: offline Defender disable wrote Start=4 in the Select\\Current control set only");
}
