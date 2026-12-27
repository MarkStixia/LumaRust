//! Конфиг LumaRust.
//!
//! Путь: `%APPDATA%\LumaRust\config.toml` на Windows,
//! `~/Library/Application Support/LumaRust/config.toml` на macOS,
//! `$XDG_CONFIG_HOME/lumarust/config.toml` (или `~/.config/lumarust`) на Linux.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// Запускать свёрнутым в трей (без окна).
    #[serde(default)]
    pub startup_minimized: bool,
    /// Sub-Zero затемнение: когда аппаратная яркость уже 0%, дальнейшее снижение
    /// плавно активирует программный оверлей поверх монитора.
    #[serde(default)]
    pub sub_zero: bool,
    /// Пер-мониторные переопределения по id монитора.
    #[serde(default)]
    pub monitors: HashMap<String, MonitorConfig>,
    /// Глобальные hotkey'ы (яркость +/-, аварийный сброс).
    #[serde(default)]
    pub hotkeys: HotkeyConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorConfig {
    /// Запомненная яркость (0..=100), применяется при старте daemon'а.
    #[serde(default)]
    pub brightness: Option<u8>,
    /// Использовать Gamma Ramp (`SetDeviceGammaRamp`) вместо оверлея (только SDR).
    #[serde(default)]
    pub gamma_ramp: bool,
}

/// Глобальные hotkey'ы. Формат строки: `"Ctrl+Alt+Shift+0"` (модификаторы через `+`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeyConfig {
    /// Увеличить яркость всех мониторов.
    #[serde(default = "default_increase")]
    pub increase: String,
    /// Уменьшить яркость всех мониторов.
    #[serde(default = "default_decrease")]
    pub decrease: String,
    /// Аварийный сброс программного затемнения.
    #[serde(default = "default_reset")]
    pub reset: String,
}

fn default_increase() -> String {
    "Ctrl+Alt+Up".to_owned()
}
fn default_decrease() -> String {
    "Ctrl+Alt+Down".to_owned()
}
fn default_reset() -> String {
    "Ctrl+Alt+Shift+0".to_owned()
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            increase: default_increase(),
            decrease: default_decrease(),
            reset: default_reset(),
        }
    }
}

/// Каталог конфига, платформозависимый.
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("LumaRust")
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join("Library")
            .join("Application Support")
            .join("LumaRust")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".config"));
        base.join("lumarust")
    }
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// Загрузить конфиг; при отсутствии файла — дефолтный. Ошибки парсинга — ошибка.
pub fn load() -> anyhow::Result<Config> {
    let path = config_path();
    if !path.exists() {
        return Ok(Config::default());
    }
    let text = std::fs::read_to_string(&path)?;
    Ok(toml::from_str(&text)?)
}

/// Сохранить конфиг (создавая каталог при необходимости).
pub fn save(cfg: &Config) -> anyhow::Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let text = toml::to_string_pretty(cfg)?;
    std::fs::write(config_path(), text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_toml_roundtrip() {
        let mut cfg = Config::default();
        cfg.startup_minimized = true;
        cfg.sub_zero = true;
        let mut mon = MonitorConfig::default();
        mon.brightness = Some(80);
        cfg.monitors.insert("ddcci|dell".to_owned(), mon);

        let text = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert!(back.startup_minimized);
        assert!(back.sub_zero);
        assert_eq!(
            back.monitors.get("ddcci|dell").unwrap().brightness,
            Some(80)
        );
    }

    #[test]
    fn missing_config_is_default() {
        // config_path может не существовать в чистом окружении — load не паникует.
        let _ = load().unwrap();
    }
}
