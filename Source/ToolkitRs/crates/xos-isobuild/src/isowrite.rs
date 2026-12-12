use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use windows::core::{Interface, BSTR, HRESULT, PCWSTR};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, VARIANT_BOOL};
use windows::Win32::Storage::Imapi::{
    EmulationNone, FsiFileSystemUDF, IBootOptions,
    IFileSystemImage, IFileSystemImage2, MsftFileSystemImage, PlatformEFI, PlatformX86,
    BootOptions as MsftBootOptions,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STATSTG, STATFLAG_NONAME,
};
use windows::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement,
};
use windows::Win32::System::Variant::{VARIANT, VT_VARIANT};

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn SHCreateStreamOnFileEx(
        file: PCWSTR,
        mode: u32,
        attributes: u32,
        create: i32,
        template: *mut c_void,
        stream: *mut *mut c_void,
    ) -> HRESULT;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn MoveFileExW(from: PCWSTR, to: PCWSTR, flags: u32) -> i32;
}

const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect() };
    let (f, t) = (wide(from), wide(to));
    let ok = unsafe { MoveFileExW(PCWSTR(f.as_ptr()), PCWSTR(t.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

const STGM_READ_DENY_WRITE: u32 = 0x20;
const CHUNK: usize = 4 * 1024 * 1024;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn hr_err(what: &str, e: windows::core::Error) -> anyhow::Error {
    anyhow!("{what} failed: HRESULT 0x{:08X} ({})", e.code().0 as u32, e.message().trim())
}

fn open_file_stream(path: &Path) -> windows::core::Result<IStream> {
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let mut raw: *mut c_void = std::ptr::null_mut();
    unsafe {
        SHCreateStreamOnFileEx(PCWSTR(wide.as_ptr()), STGM_READ_DENY_WRITE, FILE_ATTRIBUTE_NORMAL, 0, std::ptr::null_mut(), &mut raw)
            .ok()?;
        Ok(IStream::from_raw(raw))
    }
}

fn boot_options(file: &Path, platform_efi: bool) -> Result<IBootOptions> {
    let stream = open_file_stream(file).map_err(|e| hr_err(&format!("opening boot image {}", file.display()), e))?;
    unsafe {
        let bo: IBootOptions = CoCreateInstance(&MsftBootOptions, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| hr_err("creating IMAPI2FS BootOptions", e))?;
        bo.AssignBootImage(&stream).map_err(|e| hr_err("AssignBootImage", e))?;
        bo.SetPlatformId(if platform_efi { PlatformEFI } else { PlatformX86 })
            .map_err(|e| hr_err("SetPlatformId", e))?;
        bo.SetEmulation(EmulationNone).map_err(|e| hr_err("SetEmulation", e))?;
        Ok(bo)
    }
}

pub fn write_iso(
    src_dir: &Path,
    out_iso: &Path,
    volume_label: &str,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> anyhow::Result<()> {
    if !src_dir.is_dir() {
        bail!("ISO source folder not found: {}", src_dir.display());
    }
    let bios = src_dir.join(r"boot\etfsboot.com");
    let mut uefi = src_dir.join(r"efi\microsoft\boot\efisys.bin");
    let noprompt = src_dir.join(r"efi\microsoft\boot\efisys_noprompt.bin");
    if cfg!(debug_assertions) && std::env::var_os("XOS_ISO_NOPROMPT").is_some() && noprompt.is_file() {
        uefi = noprompt;
    }
    if !uefi.is_file() {
        bail!("UEFI boot image missing: {}", uefi.display());
    }
    let _com = unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_ok() {
            ComGuard(true)
        } else if hr == RPC_E_CHANGED_MODE {
            ComGuard(false)
        } else {
            bail!("CoInitializeEx failed: HRESULT 0x{:08X}", hr.0 as u32);
        }
    };

    let fs_flags = FsiFileSystemUDF.0;
    let tmp: PathBuf = {
        let mut s = out_iso.as_os_str().to_owned();
        s.push(".tmp");
        s.into()
    };
    let result = write_inner(src_dir, &tmp, volume_label, &bios, &uefi, fs_flags, progress, cancel);
    match result {
        Ok(()) => {
            replace_file(&tmp, out_iso).with_context(|| format!("renaming {} to {}", tmp.display(), out_iso.display()))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn write_inner(
    src_dir: &Path,
    tmp: &Path,
    label: &str,
    bios: &Path,
    uefi: &Path,
    fs_flags: i32,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<()> {
    use std::io::Write;
    unsafe {
        let fsi: IFileSystemImage2 = CoCreateInstance(&MsftFileSystemImage, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| hr_err("creating IMAPI2FS MsftFileSystemImage", e))?;
        let base: IFileSystemImage = fsi.cast().map_err(|e| hr_err("IFileSystemImage cast", e))?;

        base.SetFileSystemsToCreate(windows::Win32::Storage::Imapi::FsiFileSystems(
            fs_flags,
        ))
        .map_err(|e| hr_err("FileSystemsToCreate", e))?;
        base.SetUDFRevision(0x102).map_err(|e| hr_err("UDFRevision 1.02", e))?;
        base.SetFreeMediaBlocks(0).map_err(|e| hr_err("FreeMediaBlocks", e))?;
        let label: String = label.chars().take(32).collect();
        base.SetVolumeName(&BSTR::from(label.as_str())).map_err(|e| hr_err("VolumeName", e))?;

        let mut opts: Vec<IBootOptions> = Vec::new();
        if bios.is_file() {
            opts.push(boot_options(bios, false)?);
        }
        opts.push(boot_options(uefi, true)?);
        let sa = SafeArrayCreateVector(VT_VARIANT, 0, opts.len() as u32);
        if sa.is_null() {
            bail!("SafeArrayCreateVector failed (out of memory)");
        }
        let put: Result<()> = (|| {
            for (i, o) in opts.iter().enumerate() {
                let disp: IDispatch = o.cast().map_err(|e| hr_err("IBootOptions to IDispatch", e))?;
                let var = VARIANT::from(disp);
                let idx = i as i32;
                SafeArrayPutElement(sa, &idx, &var as *const VARIANT as *const c_void)
                    .map_err(|e| hr_err("SafeArrayPutElement", e))?;
            }
            fsi.SetBootImageOptionsArray(sa).map_err(|e| hr_err("BootImageOptionsArray", e))
        })();
        let _ = SafeArrayDestroy(sa);
        put?;

        let root = base.Root().map_err(|e| hr_err("Root", e))?;
        root.AddTree(&BSTR::from(src_dir.as_os_str().to_string_lossy().as_ref()), VARIANT_BOOL(0))
            .map_err(|e| hr_err(&format!("AddTree {}", src_dir.display()), e))?;

        let result = base.CreateResultImage().map_err(|e| hr_err("CreateResultImage", e))?;
        let block = result.BlockSize().map_err(|e| hr_err("BlockSize", e))? as u64;
        let blocks = result.TotalBlocks().map_err(|e| hr_err("TotalBlocks", e))? as u64;
        let stream = result.ImageStream().map_err(|e| hr_err("ImageStream", e))?;
        let mut total = blocks * block;
        let mut st = STATSTG::default();
        if stream.Stat(&mut st, STATFLAG_NONAME).is_ok() && st.cbSize > 0 {
            total = st.cbSize;
        }

        let mut out = std::fs::File::create(tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let mut buf = vec![0u8; CHUNK];
        let mut done: u64 = 0;
        progress(0, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(out);
                bail!("ISO write cancelled");
            }
            let mut got: u32 = 0;
            let hr = stream.Read(buf.as_mut_ptr() as *mut c_void, CHUNK as u32, Some(&mut got));
            if hr.is_err() {
                bail!("reading the IMAPI image stream failed: HRESULT 0x{:08X}", hr.0 as u32);
            }
            if got == 0 {
                break;
            }
            out.write_all(&buf[..got as usize]).with_context(|| format!("writing {}", tmp.display()))?;
            done += got as u64;
            progress(done.min(total.max(done)), total.max(done));
        }
        out.flush().ok();
        out.sync_all().ok();
        if done == 0 {
            bail!("IMAPI produced an empty image");
        }
    }
    Ok(())
}
