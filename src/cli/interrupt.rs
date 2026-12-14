//! Translate a console interrupt into cancellation at the next async yield.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
pub fn install() -> Result<(), String> {
    extern "C" fn handle(_: libc::c_int) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
    // The handler only performs a lock-free atomic store and can run on any thread.
    if unsafe { libc::signal(libc::SIGINT, handle as *const () as libc::sighandler_t) }
        == libc::SIG_ERR
    {
        return Err(format!(
            "cannot install the interrupt handler: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub fn install() -> Result<(), String> {
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn handle(event: u32) -> i32 {
        if matches!(event, 0 | 1) {
            INTERRUPTED.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }
    // Windows invokes this handler on a console control thread.
    if unsafe { SetConsoleCtrlHandler(handle, 1) } == 0 {
        return Err(format!(
            "cannot install the console handler: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn install() -> Result<(), String> {
    Ok(())
}

pub async fn wait() {
    while !INTERRUPTED.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
