//! Whether the owner pays for this network by the megabyte. Apple calls such a network expensive (a phone's hotspot) or constrained (Low Data Mode).

use std::ffi::c_void;
use std::sync::{Condvar, Mutex, Once};
use std::time::Duration;

use block2::{DynBlock, RcBlock};

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut c_void;
    fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
    fn nw_path_monitor_set_update_handler(
        monitor: *mut c_void,
        handler: &DynBlock<dyn Fn(*mut c_void)>,
    );
    fn nw_path_monitor_start(monitor: *mut c_void);
    fn nw_path_is_expensive(path: *mut c_void) -> bool;
    fn nw_path_is_constrained(path: *mut c_void) -> bool;
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
}

/// What macOS said last, and a signal for its first answer.
static SEEN: (Mutex<Option<bool>>, Condvar) = (Mutex::new(None), Condvar::new());

/// `None` when macOS doesn't say, which counts as not allowed to work.
pub fn unmetered() -> Option<bool> {
    static WATCHING: Once = Once::new();
    WATCHING.call_once(watch);
    let (seen, changed) = &SEEN;
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    let (seen, _) = changed
        .wait_timeout_while(seen, Duration::from_secs(2), |seen| seen.is_none())
        .unwrap_or_else(|e| e.into_inner());
    *seen
}

/// macOS calls the handler once at the start, and again when the network changes, for as long as the app runs.
fn watch() {
    let handler = RcBlock::new(|path: *mut c_void| {
        // SAFETY: macOS hands over a path that is valid during this call.
        let metered = unsafe { nw_path_is_expensive(path) || nw_path_is_constrained(path) };
        let (seen, changed) = &SEEN;
        *seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(!metered);
        changed.notify_all();
    });
    // SAFETY: the calls Apple documents for a path monitor, in their order. The monitor copies the handler and is never released.
    unsafe {
        let monitor = nw_path_monitor_create();
        nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(0, 0));
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_start(monitor);
    }
}
