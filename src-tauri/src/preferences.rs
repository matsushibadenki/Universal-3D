use crate::viewport::ViewPreferences;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Mutex};
use tauri::{Emitter, Manager};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Ja,
    Zh,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    System,
    Light,
    #[default]
    Dark,
}

impl Appearance {
    pub fn theme(self) -> Option<tauri::Theme> {
        match self {
            Self::System => None,
            Self::Light => Some(tauri::Theme::Light),
            Self::Dark => Some(tauri::Theme::Dark),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Option<Language>,
    pub appearance: Appearance,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewport: Option<ViewPreferences>,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Edit {
    Language(Language),
    Appearance(Appearance),
    Viewport(ViewPreferences),
}

const BYTE_LIMIT: u64 = 4096;

impl Preferences {
    pub fn load(path: &Path) -> Self {
        let result = || {
            if std::fs::metadata(path).ok()?.len() > BYTE_LIMIT {
                return None;
            }
            serde_json::from_slice(&std::fs::read(path).ok()?).ok()
        };
        let mut preferences: Self = result().unwrap_or_default();
        preferences.viewport = preferences.viewport.filter(ViewPreferences::valid);
        preferences
    }

    fn save(self, path: &Path) -> Result<(), String> {
        let parent = path.parent().ok_or("Missing preferences directory")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        crate::persistence::atomic_write_checked(
            path,
            BYTE_LIMIT,
            |writer| serde_json::to_writer(writer, &self).map_err(|e| e.to_string()),
            |_| Ok(()),
        )
    }
}

#[tauri::command]
pub fn get_preferences(state: tauri::State<Mutex<Preferences>>) -> Result<Preferences, String> {
    state
        .lock()
        .map(|current| *current)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_preference(
    app: tauri::AppHandle,
    state: tauri::State<Mutex<Preferences>>,
    edit: Edit,
) -> Result<Preferences, String> {
    let mut current = state.lock().map_err(|e| e.to_string())?;
    let mut next = *current;
    match edit {
        Edit::Language(language) => next.language = Some(language),
        Edit::Appearance(appearance) => next.appearance = appearance,
        Edit::Viewport(viewport) if viewport.valid() => next.viewport = Some(viewport),
        Edit::Viewport(_) => {
            return Err("Invalid viewport split / 分割位置が不正です / 视口分割位置无效".into())
        }
    }
    if next != *current {
        let path = app
            .path()
            .app_config_dir()
            .map_err(|e| e.to_string())?
            .join("preferences.json");
        next.save(&path)?;
        if current.appearance != next.appearance {
            app.set_theme(next.appearance.theme());
        }
        *current = next;
        app.emit("preferences-changed", next)
            .map_err(|e| e.to_string())?;
    }
    Ok(*current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_restore_language_appearance_and_viewport_from_disk() {
        let path =
            std::env::temp_dir().join(format!("u3d-preferences-{}.json", std::process::id()));
        let settings = Preferences {
            language: Some(Language::Zh),
            appearance: Appearance::System,
            viewport: Some(ViewPreferences {
                four: true,
                quad: [
                    crate::viewport::ViewKind::Camera,
                    crate::viewport::ViewKind::Perspective,
                    crate::viewport::ViewKind::Front,
                    crate::viewport::ViewKind::Top,
                ],
                single: crate::viewport::ViewKind::Side,
                split: [0.33, 0.62],
            }),
        };
        settings.save(&path).unwrap();
        let loaded = Preferences::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.appearance.theme(), None);
    }

    #[test]
    fn preferences_without_viewport_keep_saved_appearance() {
        let path = std::env::temp_dir().join(format!(
            "u3d-legacy-preferences-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, br#"{"language":"en","appearance":"dark"}"#).unwrap();
        let settings = Preferences::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(settings.language, Some(Language::En));
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.viewport, None);
    }
}
