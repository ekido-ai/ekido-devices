//! Kesari Ink theme tokens (light, dark, and saffron-when-working) plus optional Satoshi loader.
//! Follows `android/DESIGN.md`: flat instrument surfaces, ink & paper at rest, saffron when working.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, SharedString};

static DARK: AtomicBool = AtomicBool::new(false);
const FILE: &str = "theme";

pub fn dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub fn load(data_dir: &Path) {
    let raw = std::fs::read_to_string(data_dir.join(FILE)).unwrap_or_default();
    DARK.store(raw.trim() == "dark", Ordering::Relaxed);
}

pub fn toggle(data_dir: &Path) -> bool {
    let next = !dark();
    DARK.store(next, Ordering::Relaxed);
    let _ = std::fs::write(data_dir.join(FILE), if next { "dark" } else { "light" });
    next
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub card: u32,
    pub surface: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_soft: u32,
    pub accent_text: u32,
    pub btn_primary_bg: u32,
    pub btn_primary_fg: u32,
    pub sash_main: u32,
    pub sash_thin: u32,
    pub good: u32,
    pub warn: u32,
    pub danger: u32,
    pub danger_bg: u32,
    pub working: bool,
}

pub fn palette(working: bool, is_dark: bool) -> Palette {
    if working {
        // Signature move from android/DESIGN.md: the whole app turns saffron while working.
        return Palette {
            bg: 0xfe5000,
            card: 0xe84800,
            surface: 0xd64300,
            border: 0xff7a3d,
            text: 0xffffff,
            muted: 0xffe4d6,
            accent: 0x131e29,
            accent_soft: 0x131e29,
            accent_text: 0xffffff,
            btn_primary_bg: 0x131e29,
            btn_primary_fg: 0xffffff,
            sash_main: 0xffffff,
            sash_thin: 0x131e29,
            good: 0xffffff,
            warn: 0xffe4d6,
            danger: 0xffffff,
            danger_bg: 0x991b1b,
            working: true,
        };
    }
    if is_dark {
        Palette {
            bg: 0x0e161f,
            card: 0x15202c,
            surface: 0x1c2a38,
            border: 0x29394a,
            text: 0xf4f6f8,
            muted: 0x95a5b5,
            accent: 0xfe5000,
            accent_soft: 0x382018,
            accent_text: 0xff9d70,
            btn_primary_bg: 0xfe5000,
            btn_primary_fg: 0xffffff,
            sash_main: 0xfe5000,
            sash_thin: 0xf4f6f8,
            good: 0x34c77b,
            warn: 0xf2b035,
            danger: 0xf87171,
            danger_bg: 0x3a1c1c,
            working: false,
        }
    } else {
        Palette {
            bg: 0xf6f6f4,
            card: 0xffffff,
            surface: 0xf0f0ed,
            border: 0xdcdcd7,
            text: 0x131e29,
            muted: 0x5f6b76,
            accent: 0xfe5000,
            accent_soft: 0xffede4,
            accent_text: 0xb83a00,
            btn_primary_bg: 0xfe5000,
            btn_primary_fg: 0xffffff,
            sash_main: 0xfe5000,
            sash_thin: 0x131e29,
            good: 0x16a34a,
            warn: 0xd97706,
            danger: 0xb91c1c,
            danger_bg: 0xfef2f2,
            working: false,
        }
    }
}

/// Loads Satoshi beside the exe (`fonts/satoshi.ttf`), in `windows/assets/fonts/satoshi.ttf`, or
/// `%LOCALAPPDATA%\Ekido\fonts\satoshi.ttf` (fetched via `get-font.ps1` / `get-font.sh`, never committed).
pub fn load_font(cx: &mut App, data_dir: &Path) -> SharedString {
    let mut candidates = Vec::with_capacity(3);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("fonts").join("satoshi.ttf"));
    }
    candidates.push(Path::new("assets/fonts/satoshi.ttf").to_path_buf());
    candidates.push(data_dir.join("fonts").join("satoshi.ttf"));
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path)
            && cx.text_system().add_fonts(vec![bytes.into()]).is_ok()
        {
            return SharedString::from("Satoshi");
        }
    }
    SharedString::from("Segoe UI")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_toggle_persists() {
        let dir = std::env::temp_dir().join(format!("ekido-theme-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), "light").unwrap();
        load(&dir);
        assert!(!dark());
        assert!(toggle(&dir));
        load(&dir);
        assert!(dark());
        let p = palette(true, false);
        assert_eq!(p.bg, 0xfe5000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
