//! Lets the process end while the speech model is still loaded.
//!
//! The graphics chip library checks at exit that every model was freed, and
//! aborts if not. The model stays loaded until Misa quits, also when macOS
//! ends the app at logout, so the exit skips that library's cleanup: the
//! system frees the memory anyway.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Once;

static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

/// The code the process ends with once a model was loaded. An exit handler
/// cannot read the code passed to `exit`, so a failure is noted here first.
pub fn set_exit_code(code: i32) {
    EXIT_CODE.store(code, Ordering::Relaxed);
}

/// Call before a model is loaded.
pub(super) fn skip_library_cleanup_at_exit() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        // Exit handlers run last registered first. This call makes the library
        // register its cleanup now, so the handler below runs before it.
        whisper_rs::print_system_info();
        // SAFETY: the handler only ends the process.
        unsafe { libc::atexit(end_process) };
    });
}

extern "C" fn end_process() {
    // SAFETY: `_exit` ends the process without running other exit handlers.
    unsafe { libc::_exit(EXIT_CODE.load(Ordering::Relaxed)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_CHILD: &str = "MISA_TEST_QUIT_CHILD";

    extern "C" fn library_cleanup_that_aborts() {
        std::process::abort();
    }

    #[test]
    fn exit_skips_a_cleanup_that_aborts_and_keeps_the_exit_code() {
        if std::env::var_os(IN_CHILD).is_some() {
            // SAFETY: the handler only ends this child process.
            unsafe { libc::atexit(library_cleanup_that_aborts) };
            skip_library_cleanup_at_exit();
            set_exit_code(3);
            std::process::exit(3);
        }
        let name = "transcription::whisper::quit::tests::exit_skips_a_cleanup_that_aborts_and_keeps_the_exit_code";
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(IN_CHILD, "1")
            .output()
            .unwrap()
            .status;
        assert_eq!(status.code(), Some(3), "{status}");
    }
}
