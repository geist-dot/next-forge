#![windows_subsystem = "windows"]
mod desktop;
mod render;
fn main() {
    if let Err(e) = start() {
        if !std::env::args().any(|s| s == "--engine") {
            let msg: Vec<u16> = format!("NEXT Forge 未能启动。\n{e:#}\0")
                .encode_utf16()
                .collect();
            let title: Vec<u16> = "NEXT Forge\0".encode_utf16().collect();
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    msg.as_ptr(),
                    title.as_ptr(),
                    0x10,
                );
            }
        }
        let _ = std::fs::write(
            next_forge::root().join("engine-error.txt"),
            format!("{e:#}"),
        );
    }
}
fn start() -> anyhow::Result<()> {
    next_forge::init()?;
    if std::env::args().any(|s| s == "--engine") {
        return next_forge::engine::serve();
    }
    next_forge::engine::ensure_running()?;
    desktop::open().map_err(|e| anyhow::anyhow!("{e}"))
}
