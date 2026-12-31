//! Local folders used by Ekido for Windows. Never reads or copies `~/.ekido/provider.key`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub kit_root: PathBuf,
    pub settings_file: PathBuf,
    pub earnings_cache: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self, String> {
        let base = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        }
        .ok_or_else(|| "Could not find the local app data folder.".to_string())?;

        Ok(Self::from_base(base.join("Ekido")))
    }

    pub fn from_base(data_dir: PathBuf) -> Self {
        let downloads_dir = data_dir.join("downloads");
        let kit_root = data_dir.join("kit");
        let settings_file = data_dir.join("settings.json");
        let earnings_cache = data_dir.join("earnings.json");
        Self {
            data_dir,
            downloads_dir,
            kit_root,
            settings_file,
            earnings_cache,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.downloads_dir)
            .map_err(|e| format!("Could not create download folder: {e}"))?;
        std::fs::create_dir_all(&self.kit_root)
            .map_err(|e| format!("Could not create kit folder: {e}"))?;
        Ok(())
    }

    pub fn kit_dir(&self) -> PathBuf {
        self.kit_root.join("ekido-provider")
    }

    pub fn setup_script(&self) -> PathBuf {
        self.kit_dir().join("setup.ps1")
    }

    pub fn join_script(&self) -> PathBuf {
        self.kit_dir().join("join.ps1")
    }

    pub fn account_script(&self) -> PathBuf {
        self.kit_dir().join("account.ps1")
    }

    pub fn device_linked_file(&self) -> PathBuf {
        self.data_dir.join("device-linked")
    }

    pub fn bulk_linked_file(&self) -> PathBuf {
        self.data_dir.join("bulk-linked")
    }

    pub fn pending_result_file(&self) -> PathBuf {
        self.data_dir.join("pending-result.bin")
    }

    pub fn rounds_file(&self) -> PathBuf {
        self.data_dir.join("rounds.json")
    }

    pub fn is_kit_installed(&self) -> bool {
        is_kit_installed_at(&self.kit_dir())
    }

    /// Written only after `setup.ps1` succeeds. Unpacking a kit again removes it with the old folder.
    pub fn mark_setup_complete(&self) -> Result<(), String> {
        std::fs::write(self.kit_dir().join(SETUP_DONE), b"")
            .map_err(|e| format!("Could not record that setup finished: {e}"))
    }

    pub fn workdir(&self) -> PathBuf {
        self.data_dir.join("runs")
    }
}

pub fn is_kit_installed_at(kit_dir: &Path) -> bool {
    let py = if cfg!(windows) {
        kit_dir.join(".venv").join("Scripts").join("python.exe")
    } else {
        kit_dir.join(".venv").join("bin").join("python")
    };
    // setup.ps1 makes .venv first, so Python being there doesn't mean setup finished.
    kit_dir.join("join.ps1").is_file() && py.is_file() && kit_dir.join(SETUP_DONE).is_file()
}

const SETUP_DONE: &str = ".setup-complete";

/// Stops a setup that would fill the drive. The sizes are generous estimates, not measurements: the
/// GPU build of PyTorch is several times the CPU one, and pip needs room to unpack it.
pub fn check_free_space(dir: &Path) -> Result<(), String> {
    match free_bytes(dir) {
        Some(free) => enough_space(free, has_nvidia()),
        // Unknown is not a reason to block: setup will say if it runs out.
        None => Ok(()),
    }
}

fn enough_space(free: u64, nvidia: bool) -> Result<(), String> {
    const GB: u64 = 1 << 30;
    let need = if nvidia { 12 } else { 4 };
    if free >= need * GB {
        return Ok(());
    }
    Err(format!(
        "Not enough space on this drive: {:.1} GB free, setup needs about {need} GB. Free some space and try again.",
        free as f64 / GB as f64
    ))
}

fn has_nvidia() -> bool {
    std::env::var_os("SystemRoot").is_some_and(|root| {
        PathBuf::from(root)
            .join("System32/nvidia-smi.exe")
            .is_file()
    })
}

#[cfg(windows)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// Whether a job is training now. The agent touches `<job>/attempt_<n>/lease` every 2 seconds while
/// one runs; it logs nothing when a job starts or finishes.
pub fn has_live_run(workdir: &Path) -> bool {
    let dirs = |p: &Path| {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect::<Vec<_>>()
    };
    dirs(workdir).iter().flat_map(|job| dirs(job)).any(|run| {
        std::fs::metadata(run.join("lease"))
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().map_or(true, |age| age.as_secs() < 10))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_setup_on_a_nearly_full_drive() {
        assert!(enough_space(3 << 30, false).is_err());
        assert!(enough_space(5 << 30, false).is_ok());
        assert!(enough_space(5 << 30, true).is_err());
    }

    #[test]
    fn needs_finished_setup_and_sees_a_live_run() {
        let dir = std::env::temp_dir().join(format!("ekido-paths-test-{}", std::process::id()));
        let paths = AppPaths::from_base(dir.clone());
        let py = if cfg!(windows) {
            paths.kit_dir().join(".venv/Scripts/python.exe")
        } else {
            paths.kit_dir().join(".venv/bin/python")
        };
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        std::fs::write(&py, b"").unwrap();
        std::fs::write(paths.join_script(), b"").unwrap();
        assert!(!paths.is_kit_installed());
        paths.mark_setup_complete().unwrap();
        assert!(paths.is_kit_installed());

        assert!(!has_live_run(&paths.workdir()));
        let run = paths.workdir().join("0a1b2c3d-4e5/attempt_1");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("lease"), b"").unwrap();
        assert!(has_live_run(&paths.workdir()));

        std::fs::remove_dir_all(dir).unwrap();
    }
}
