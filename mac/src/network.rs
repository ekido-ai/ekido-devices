//! Whether there is a network, and whether the owner pays for it by the megabyte. Apple calls such a network expensive (a phone's hotspot) or
//! constrained (Low Data Mode).

use std::ffi::{c_int, c_void};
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
    fn nw_path_get_status(path: *mut c_void) -> c_int;
    fn nw_path_is_expensive(path: *mut c_void) -> bool;
    fn nw_path_is_constrained(path: *mut c_void) -> bool;
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    Unmetered,
    Metered,
    Gone,
}

/// What macOS said last, and a signal for its first answer.
static SEEN: (Mutex<Option<Network>>, Condvar) = (Mutex::new(None), Condvar::new());

/// `None` when macOS doesn't say, which counts as not allowed to work.
pub fn now() -> Option<Network> {
    static WATCHING: Once = Once::new();
    WATCHING.call_once(watch);
    let (seen, changed) = &SEEN;
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    let (seen, _) = changed
        .wait_timeout_while(seen, Duration::from_secs(2), |seen| seen.is_none())
        .unwrap_or_else(|e| e.into_inner());
    *seen
}

/// Apple's `nw_path_status_t`: 0 is invalid, 1 connected, 2 not connected, and 3 is connected as soon as somebody asks for something.
fn read(status: c_int, metered: bool) -> Network {
    match status {
        1 | 3 if metered => Network::Metered,
        1 | 3 => Network::Unmetered,
        _ => Network::Gone,
    }
}

/// macOS calls the handler once at the start, and again when the network changes, for as long as the app runs.
fn watch() {
    let handler = RcBlock::new(|path: *mut c_void| {
        // SAFETY: macOS hands over a path that is valid during this call.
        let (status, metered) = unsafe {
            (
                nw_path_get_status(path),
                nw_path_is_expensive(path) || nw_path_is_constrained(path),
            )
        };
        let (seen, changed) = &SEEN;
        *seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(read(status, metered));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_that_is_gone_is_not_a_free_one() {
        assert_eq!(read(1, false), Network::Unmetered);
        assert_eq!(read(1, true), Network::Metered);
        // A VPN that connects when it is needed: the first request makes the connection.
        assert_eq!(read(3, false), Network::Unmetered);
        assert_eq!(read(2, false), Network::Gone);
        assert_eq!(read(0, false), Network::Gone);
    }
}
