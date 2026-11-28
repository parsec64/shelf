use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::constants::{SETTINGS, SETTINGS_FILE_NAME};
use crate::data::ensure_data_dir;
use crate::utils::logger::{log_debug, log_info, log_warn};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppScreen {
    #[default]
    Home,
    Dashboard,
    Settings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    Small,
    #[default]
    Normal,
    Large,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    #[default]
    Bash,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    #[default]
    Gnome,
    // Konsole,
    // Kitty,
    // Xterm,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SettingsInfo {
    pub theme: AppTheme,
    pub screen: AppScreen,
    pub text_size: TextSize,
    pub shell: ShellKind,
    pub terminal: TerminalKind,
}

// Load settings to cache
pub fn load_settings() -> Result<SettingsInfo, String> {
    // Path
    let path = settings_path()?;
    log_info(&format!("Settings path: {:?}", path));

    // Settings
    let settings: SettingsInfo = match path.exists() {
        true => match fs::read_to_string(&path) {
            Ok(content) => match serde_json::from_str::<SettingsInfo>(&content) {
                Ok(settings) => {
                    log_debug("Loaded settings from disk");
                    settings
                }
                Err(e) => {
                    let _ = fs::rename(&path, path.with_extension("json.bak")); // old file
                    log_warn(&format!(
                        "Failed to parse settings from json, using default: {}",
                        e
                    ));
                    write_default_settings()?
                }
            },
            Err(e) => {
                log_warn(&format!(
                    "Failed to read settings json, using default: {}",
                    e
                ));
                write_default_settings()?
            }
        },
        false => {
            log_warn("Failed to read settings from disk, using default");
            write_default_settings()?
        }
    };

    // save cache
    *cache().lock().map_err(|e| e.to_string())? = settings.clone();
    log_debug("Saved settings to cache");

    Ok(settings)
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(ensure_data_dir()?.join(SETTINGS_FILE_NAME))
}

fn cache() -> &'static Mutex<SettingsInfo> {
    SETTINGS.get_or_init(|| Mutex::new(SettingsInfo::default()))
}

fn write_default_settings() -> Result<SettingsInfo, String> {
    let settings = SettingsInfo::default();
    write_settings(&settings)?;
    Ok(settings)
}

fn write_settings(settings: &SettingsInfo) -> Result<(), String> {
    let path = settings_path()?;
    let raw = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;
    fs::write(path, raw).map_err(|e| format!("Failed to write settings: {e}"))?;
    Ok(())
}

pub fn save_setting<T: Clone>(
    current: &mut T,
    value: T,
    field: impl FnOnce(&mut SettingsInfo) -> &mut T,
) -> Result<(), String> {
    let mut guard = cache().lock().map_err(|e| e.to_string())?;
    let mut settings = guard.clone();
    *field(&mut settings) = value.clone();

    log_info("Saving settings");
    write_settings(&settings)?;
    *guard = settings;
    *current = value;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_preserve_preferences_and_drop_removed_fields_on_save() {
        let json = r#"{"theme":"light","screen":"dashboard","text_size":"large","shell":"bash","terminal":"gnome","run_mode":"reuse_session","keep_open":false}"#;
        let settings: SettingsInfo = serde_json::from_str(json).unwrap();
        assert_eq!(
            serde_json::to_value(settings).unwrap(),
            serde_json::json!({
                "theme": "light", "screen": "dashboard", "text_size": "large",
                "shell": "bash", "terminal": "gnome"
            })
        );
    }
}
