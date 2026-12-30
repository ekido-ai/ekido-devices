//! Reads live GPU name, temperature, load and VRAM via `nvidia-smi`.
//! Never invents numbers: returns `None` when no NVIDIA GPU is present.

use std::process::Command;

use serde::Serialize;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum GpuStatus {
    Detected(GpuInfo),
    /// `nvidia-smi` executable was not found on this PC.
    NoNvidia,
    /// `nvidia-smi` ran or exists, but querying it failed or returned unparseable output.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GpuInfo {
    pub name: String,
    pub temp_c: u32,
    pub util_pct: u32,
    pub mem_used_mib: u32,
    pub mem_total_mib: u32,
}

impl GpuInfo {
    pub fn mem_ratio(&self) -> f32 {
        if self.mem_total_mib == 0 {
            0.0
        } else {
            (self.mem_used_mib as f32 / self.mem_total_mib as f32).clamp(0.0, 1.0)
        }
    }

    pub fn mem_label(&self) -> String {
        format!(
            "{:.1} / {:.1} GB",
            self.mem_used_mib as f32 / 1024.0,
            self.mem_total_mib as f32 / 1024.0
        )
    }
}

pub fn probe_gpu() -> GpuStatus {
    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return GpuStatus::NoNvidia,
        Err(_) => return GpuStatus::Unavailable,
    };
    if !output.status.success() {
        return GpuStatus::Unavailable;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    match parse_nvidia_smi(&text) {
        Some(info) => GpuStatus::Detected(info),
        None => GpuStatus::Unavailable,
    }
}

pub fn parse_nvidia_smi(output: &str) -> Option<GpuInfo> {
    let line = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.len() < 5 || parts[0].is_empty() {
        return None;
    }
    Some(GpuInfo {
        name: parts[0].to_string(),
        temp_c: parts[1].parse().ok()?,
        util_pct: parts[2].parse().ok()?,
        mem_used_mib: parts[3].parse().ok()?,
        mem_total_mib: parts[4].parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_csv_line() {
        let sample = "NVIDIA GeForce RTX 3060 Laptop GPU, 64, 87, 4210, 6144\n";
        let info = parse_nvidia_smi(sample).expect("valid nvidia-smi line");
        assert_eq!(info.name, "NVIDIA GeForce RTX 3060 Laptop GPU");
        assert_eq!(info.temp_c, 64);
        assert_eq!(info.util_pct, 87);
        assert_eq!(info.mem_label(), "4.1 / 6.0 GB");
    }

    #[test]
    fn rejects_empty_or_incomplete_output() {
        assert!(parse_nvidia_smi("").is_none());
        assert!(parse_nvidia_smi("No devices found").is_none());
        assert!(parse_nvidia_smi("RTX 3060, N/A, 0, 0, 6144").is_none());
    }
}
