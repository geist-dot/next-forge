//! Keep one already-open handle to the last published snapshot. This caches no
//! authority or decoded data. Recheck the actual file ID through the path on each
//! use. A new file from another process causes an immediate fallback to normal I/O.
use super::*;
use std::{
    io::{Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    sync::Mutex,
};
#[repr(C)]
#[derive(Default, PartialEq, Eq)]
struct Identity {
    volume: u64,
    id: [u8; 16],
}
fn identity(f: &File) -> Option<Identity> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut std::ffi::c_void,
            class: i32,
            info: *mut Identity,
            size: u32,
        ) -> i32;
    }
    let mut out = Identity::default();
    // SAFETY: FileIdInfo (18) fills one FILE_ID_INFO. f stays alive and out
    // is a writable, correctly aligned buffer for the entire synchronous call.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            f.as_raw_handle(),
            18,
            &mut out,
            std::mem::size_of::<Identity>() as u32,
        )
    };
    (ok != 0 && out.id != [0; 16]).then_some(out)
}
static LAST: Mutex<Option<(PathBuf, Identity, File)>> = Mutex::new(None);
// Avoid replacing an open destination held by this writer on Windows.
pub(super) fn release(path: &Path) {
    if let Ok(mut last) = LAST.lock()
        && last.as_ref().is_some_and(|(p, _, _)| p == path)
    {
        *last = None;
    }
}
pub(super) fn remember(path: &Path, f: File) {
    if let Some(key) = identity(&f)
        && let Ok(mut guard) = LAST.lock()
    {
        *guard = Some((path.into(), key, f));
    }
}
pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    if let Ok(mut guard) = LAST.try_lock()
        && let Some((p, key, f)) = guard.as_mut()
        && p == path
        && let Ok(current) = File::options().read(true).access_mode(128).open(path)
        && identity(&current).as_ref() == Some(&*key)
    {
        f.seek(SeekFrom::Start(0))?;
        let mut out = Vec::with_capacity(f.metadata()?.len() as usize);
        f.read_to_end(&mut out)?;
        return Ok(out);
    }
    Ok(fs::read(path)?)
}
