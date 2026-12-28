//! A seal checked early in a long queue scan can change while a later input
//! is being read. Arm before hashing. At claim time only poll the signal,
//! never recursively read a project under SQLite's writer lock.
use std::{io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
        FindFirstChangeNotificationW,
    },
    System::Threading::WaitForSingleObject,
};

pub(super) struct Changes(HANDLE);

impl Changes {
    pub fn arm(path: &Path) -> io::Result<Self> {
        let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: name is NUL-terminated and lives through the call.
        let handle = unsafe { FindFirstChangeNotificationW(name.as_ptr(), 1, filter) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    pub fn unchanged(&self) -> bool {
        // SAFETY: we exclusively own this live notification handle.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        // SAFETY: closed once with the API paired with FindFirstChangeNotificationW.
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}
