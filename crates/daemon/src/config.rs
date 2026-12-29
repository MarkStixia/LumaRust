//! Конфиг LumaRust.
//!
//! Путь: `%APPDATA%\LumaRust\config.toml` на Windows,
//! `~/Library/Application Support/LumaRust/config.toml` на macOS,
//! `$XDG_CONFIG_HOME/lumarust/config.toml` (или `~/.config/lumarust`) на Linux.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Запускать свёрнутым в трей (без окна).
    #[serde(default)]
    pub startup_minimized: bool,
    /// Sub-Zero затемнение: когда аппаратная яркость уже 0%, дальнейшее снижение
    /// плавно активирует программный оверлей поверх монитора.
    #[serde(default)]
    pub sub_zero: bool,
    /// Тема интерфейса: `"System"` | `"Dark"` | `"Light"`.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Язык интерфейса: `"System"` | `"Russian"` | `"English"`.
    #[serde(default = "default_language")]
    pub language: String,
    /// Связывать яркость всех мониторов (двигать ползунок — менять все).
    #[serde(default)]
    pub link_default: bool,
    /// Запускать LumaRust при входе в Windows (запись в `HKCU\...\Run`).
    #[serde(default)]
    pub autostart: bool,
    /// Восстанавливать запомненную яркость мониторов при старте (v1.0).
    /// Если false — при старте берётся текущая (аппаратная) яркость монитора.
    #[serde(default = "default_restore_on_startup")]
    pub restore_on_startup: bool,
    /// Пер-мониторные переопределения по id монитора.
    #[serde(default)]
    pub monitors: HashMap<String, MonitorConfig>,
    /// Глобальные hotkey'ы (яркость +/-, аварийный сброс).
    #[serde(default)]
    pub hotkeys: HotkeyConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            startup_minimized: false,
            sub_zero: false,
            theme: default_theme(),
            language: default_language(),
            link_default: false,
            autostart: false,
            restore_on_startup: default_restore_on_startup(),
            monitors: HashMap::new(),
            hotkeys: HotkeyConfig::default(),
        }
    }
}

fn default_theme() -> String {
    "System".to_owned()
}

fn default_language() -> String {
    "System".to_owned()
}

fn default_restore_on_startup() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorConfig {
    /// Запомненная яркость (0..=100), применяется при старте daemon'а.
    #[serde(default)]
    pub brightness: Option<u8>,
    /// Использовать Gamma Ramp (`SetDeviceGammaRamp`) вместо оверлея (только SDR).
    #[serde(default)]
    pub gamma_ramp: bool,
    /// Пользовательское имя монитора (переопределяет имя из EDID/WMI).
    #[serde(default)]
    pub name: Option<String>,
    /// Скрыть монитор из flyout.
    #[serde(default)]
    pub hidden: bool,
    /// Индивидуальный Sub-Zero для монитора (переопределяет глобальный флаг).
    #[serde(default)]
    pub sub_zero: Option<bool>,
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
        cfg.theme = "Dark".to_owned();
        cfg.autostart = true;
        let mut mon = MonitorConfig::default();
        mon.brightness = Some(80);
        mon.name = Some("Dell U2723QE".to_owned());
        mon.hidden = true;
        mon.sub_zero = Some(true);
        cfg.monitors.insert("ddcci|dell".to_owned(), mon);

        let text = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert!(back.startup_minimized);
        assert!(back.sub_zero);
        assert_eq!(back.theme, "Dark");
        assert!(back.autostart);
        let m = back.monitors.get("ddcci|dell").unwrap();
        assert_eq!(m.brightness, Some(80));
        assert_eq!(m.name.as_deref(), Some("Dell U2723QE"));
        assert!(m.hidden);
        assert_eq!(m.sub_zero, Some(true));
    }

    #[test]
    fn missing_config_is_default() {
        // config_path может не существовать в чистом окружении — load не паникует.
        let _ = load().unwrap();
    }

    #[test]
    fn default_theme_is_system() {
        assert_eq!(Config::default().theme, "System");
    }
}
