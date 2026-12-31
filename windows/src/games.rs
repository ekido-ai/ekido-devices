//! Fast, zero-subprocess Windows game detection using Win32 process snapshots.
//! Process names stay local to pause/resume GPU work and are never sent anywhere.

/// Lowercase executable names of common PC games that need the GPU.
pub const DEFAULT_GAMES: &[&str] = &[
    "valorant-win64-shipping.exe",
    "cs2.exe",
    "csgo.exe",
    "dota2.exe",
    "gta5.exe",
    "gtav.exe",
    "rdr2.exe",
    "eldenring.exe",
    "cyberpunk2077.exe",
    "fortniteclient-win64-shipping.exe",
    "r5apex.exe",
    "rocketleague.exe",
    "overwatch.exe",
    "league of legends.exe",
    "tslgame.exe",
    "cod.exe",
    "modernwarfare.exe",
    "witcher3.exe",
    "bg3.exe",
    "bg3_dx11.exe",
    "hogwartslegacy.exe",
    "starfield.exe",
    "helldivers2.exe",
    "rainbowsix.exe",
    "destiny2.exe",
    "warframe.x64.exe",
    "genshinimpact.exe",
    "palworld-win64-shipping.exe",
    "b1-win64-shipping.exe",
    "forzahorizon5.exe",
    "fc24.exe",
    "fc25.exe",
    "minecraft.windows.exe",
    "rustclient.exe",
    "marvel-win64-shipping.exe",
    "deadlock.exe",
    "pathofexile2.exe",
    "pathofexile_x64.exe",
    "sekiro.exe",
    "darksoulsiii.exe",
    "armoredcore6.exe",
];

/// Checks running processes and returns the first matching game name (display-friendly).
pub fn find_running_game(extra_games: &[String]) -> Option<String> {
    let running = running_process_names();
    match_game_process(&running, extra_games)
}

/// Pure matcher so game detection can be unit-tested on any OS.
pub fn match_game_process(running_names: &[String], extra_games: &[String]) -> Option<String> {
    for raw in running_names {
        let lower = raw.trim().to_ascii_lowercase();
        if DEFAULT_GAMES.iter().any(|g| *g == lower)
            || extra_games.iter().any(|g| g.eq_ignore_ascii_case(&lower))
        {
            return Some(friendly_game_name(&lower));
        }
    }
    None
}

fn friendly_game_name(exe: &str) -> String {
    match exe {
        "valorant-win64-shipping.exe" => "VALORANT".to_string(),
        "cs2.exe" | "csgo.exe" => "Counter-Strike".to_string(),
        "dota2.exe" => "Dota 2".to_string(),
        "gta5.exe" | "gtav.exe" => "GTA V".to_string(),
        "rdr2.exe" => "Red Dead Redemption 2".to_string(),
        "eldenring.exe" => "Elden Ring".to_string(),
        "cyberpunk2077.exe" => "Cyberpunk 2077".to_string(),
        "fortniteclient-win64-shipping.exe" => "Fortnite".to_string(),
        "r5apex.exe" => "Apex Legends".to_string(),
        "rocketleague.exe" => "Rocket League".to_string(),
        "overwatch.exe" => "Overwatch".to_string(),
        "league of legends.exe" => "League of Legends".to_string(),
        "witcher3.exe" => "The Witcher 3".to_string(),
        "bg3.exe" | "bg3_dx11.exe" => "Baldur's Gate 3".to_string(),
        "minecraft.windows.exe" => "Minecraft".to_string(),
        other => other.trim_end_matches(".exe").to_string(),
    }
}

#[cfg(windows)]
fn running_process_names() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut names = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return names;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                if let Ok(name) = String::from_utf16(&entry.szExeFile[..len]) {
                    names.push(name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    names
}

#[cfg(not(windows))]
fn running_process_names() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_and_extra_games_case_insensitively() {
        let running = vec![
            "explorer.exe".to_string(),
            "VALORANT-Win64-Shipping.exe".to_string(),
        ];
        assert_eq!(match_game_process(&running, &[]), Some("VALORANT".into()));

        let custom = vec!["myindiegame.exe".to_string()];
        let running_custom = vec!["MyIndieGame.EXE".to_string()];
        assert_eq!(
            match_game_process(&running_custom, &custom),
            Some("myindiegame".into())
        );

        let idle = vec!["explorer.exe".to_string(), "code.exe".to_string()];
        assert_eq!(match_game_process(&idle, &custom), None);
    }
}
