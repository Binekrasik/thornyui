//! Desktop preferences the runtime applies to every window's [`Ui`](thornyui_widgets::Ui).
use std::{path::PathBuf, process::Command, time::Duration};
use thornyui_widgets::CursorBlink;

/// Sentinel timeout (GTK/GNOME `G_MAXINT`) meaning blink indefinitely.
const INFINITE_BLINK_TIMEOUT_SECS: u64 = i32::MAX as u64;

/// The text cursor blink rate the desktop environment asks for.
///
/// Checks in order:
/// 1. `THORNYUI_CURSOR_BLINK_MS` (and optional `THORNYUI_CURSOR_BLINK_TIMEOUT_SECS`), where
///    `0` disables blinking.
/// 2. KDE's `kdeglobals` (`[KDE]` `CursorBlinkRate`) when running on KDE Plasma.
/// 3. GTK 4 / GTK 3 `settings.ini` (`gtk-cursor-blink`, `gtk-cursor-blink-time`,
///    `gtk-cursor-blink-timeout`).
/// 4. GNOME / dconf `gsettings` (`org.gnome.desktop.interface` `cursor-blink*`).
/// 5. KDE `kdeglobals` fallback on non-KDE desktops.
/// 6. [`CursorBlink::default`].
pub(super) fn cursor_blink() -> CursorBlink {
    if let Some(env_blink) = blink_from_env() {
        return env_blink;
    }
    let is_kde = std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|desktop| desktop.to_ascii_lowercase().contains("kde"));
    if is_kde && let Some(kde) = blink_from_kde() {
        return kde;
    }
    if let Some(gtk) = blink_from_gtk_ini() {
        return gtk;
    }
    if let Some(gnome) = blink_from_gsettings() {
        return gnome;
    }
    if !is_kde && let Some(kde) = blink_from_kde() {
        return kde;
    }
    CursorBlink::default()
}

fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

fn blink_from_env() -> Option<CursorBlink> {
    let raw = std::env::var("THORNYUI_CURSOR_BLINK_MS").ok()?;
    let ms: u64 = raw.trim().parse().ok()?;
    if ms == 0 {
        return Some(CursorBlink::disabled());
    }
    let timeout = match std::env::var("THORNYUI_CURSOR_BLINK_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        Some(0) => None,
        Some(secs) => Some(Duration::from_secs(secs)),
        None => CursorBlink::default().timeout,
    };
    Some(CursorBlink::new(Duration::from_millis(ms)).with_timeout(timeout))
}

fn blink_from_kde() -> Option<CursorBlink> {
    let path = config_dir()?.join("kdeglobals");
    let content = std::fs::read_to_string(path).ok()?;
    parse_kde_globals(&content)
}

fn blink_from_gtk_ini() -> Option<CursorBlink> {
    let base = config_dir()?;
    for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(content) = std::fs::read_to_string(base.join(rel))
            && let Some(blink) = parse_gtk_ini(&content)
        {
            return Some(blink);
        }
    }
    None
}

fn blink_from_gsettings() -> Option<CursorBlink> {
    let read = |key: &str| -> Option<String> {
        let out = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", key])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let enabled = read("cursor-blink")?;
    if enabled == "false" {
        return Some(CursorBlink::disabled());
    }
    let period_ms: u64 = read("cursor-blink-time")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1200);
    if period_ms == 0 {
        return Some(CursorBlink::disabled());
    }
    let timeout = read("cursor-blink-timeout")
        .and_then(|s| s.parse::<u64>().ok())
        .map_or(CursorBlink::default().timeout, |secs| {
            (secs > 0 && secs < INFINITE_BLINK_TIMEOUT_SECS).then(|| Duration::from_secs(secs))
        });
    Some(CursorBlink::new(Duration::from_millis(period_ms)).with_timeout(timeout))
}

fn parse_kde_globals(content: &str) -> Option<CursorBlink> {
    let mut in_kde = false;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_kde = line == "[KDE]";
            continue;
        }
        if in_kde
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "CursorBlinkRate"
            && let Ok(ms) = value.trim().parse::<u64>()
        {
            return Some(if ms == 0 {
                CursorBlink::disabled()
            } else {
                CursorBlink::new(Duration::from_millis(ms))
            });
        }
    }
    None
}

fn parse_gtk_ini(content: &str) -> Option<CursorBlink> {
    let mut in_settings = false;
    let mut enabled: Option<bool> = None;
    let mut time_ms: Option<u64> = None;
    let mut timeout_secs: Option<u64> = None;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_settings = line == "[Settings]";
            continue;
        }
        if !in_settings {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "gtk-cursor-blink" => {
                enabled = match value.to_ascii_lowercase().as_str() {
                    "0" | "false" | "no" => Some(false),
                    "1" | "true" | "yes" => Some(true),
                    _ => enabled,
                };
            }
            "gtk-cursor-blink-time" => {
                if let Ok(ms) = value.parse::<u64>() {
                    time_ms = Some(ms);
                }
            }
            "gtk-cursor-blink-timeout" => {
                if let Ok(secs) = value.parse::<u64>() {
                    timeout_secs = Some(secs);
                }
            }
            _ => {}
        }
    }
    if enabled.is_none() && time_ms.is_none() && timeout_secs.is_none() {
        return None;
    }
    if enabled == Some(false) || time_ms == Some(0) {
        return Some(CursorBlink::disabled());
    }
    let period = Duration::from_millis(time_ms.unwrap_or(1200));
    let timeout = match timeout_secs {
        Some(0) => None,
        Some(secs) if secs >= INFINITE_BLINK_TIMEOUT_SECS => None,
        Some(secs) => Some(Duration::from_secs(secs)),
        None => CursorBlink::default().timeout,
    };
    Some(CursorBlink::new(period).with_timeout(timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_blink_parses_gtk_and_kde_settings() {
        let gtk_on = "[Settings]\ngtk-cursor-blink=1\ngtk-cursor-blink-time=800\ngtk-cursor-blink-timeout=15\n";
        assert_eq!(
            parse_gtk_ini(gtk_on),
            Some(CursorBlink {
                period: Some(Duration::from_millis(800)),
                timeout: Some(Duration::from_secs(15)),
            })
        );
        let gtk_off = "[Settings]\ngtk-cursor-blink=false\ngtk-cursor-blink-time=1200\n";
        assert_eq!(parse_gtk_ini(gtk_off), Some(CursorBlink::disabled()));
        assert_eq!(parse_gtk_ini("[Settings]\ngtk-theme-name=Adwaita\n"), None);

        let kde_on = "[General]\nColorScheme=Breeze\n[KDE]\nCursorBlinkRate=1000\n";
        assert_eq!(
            parse_kde_globals(kde_on),
            Some(CursorBlink::new(Duration::from_millis(1000)))
        );
        let kde_off = "[KDE]\nCursorBlinkRate=0\n";
        assert_eq!(parse_kde_globals(kde_off), Some(CursorBlink::disabled()));
    }
}
