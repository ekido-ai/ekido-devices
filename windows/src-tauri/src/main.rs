#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The starting point of the Windows app: a window that shows the app's state. The kit isn't connected yet, so it says so.
//! What to build is in `windows/README.md`.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
// The four other states come with the kit.
#[allow(dead_code)]
enum State {
    NotInstalled,
    Installing,
    Ready,
    Working,
    Paused,
}

#[tauri::command]
fn state() -> State {
    State::NotInstalled
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![state])
        .run(tauri::generate_context!())
        .expect("the Ekido window could not start");
}
