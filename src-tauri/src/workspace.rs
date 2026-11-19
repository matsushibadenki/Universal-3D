//! Versioned workspace preferences, independent of document content and history.
use serde::{Deserialize, Serialize};
use std::path::Path;
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    version: u32,
    pub floating: Vec<String>,
    #[serde(default)]
    pub dock: DockLayout,
    #[serde(default)]
    pub geometry: std::collections::BTreeMap<String, PanelGeometry>,
}
pub type DockLayout = std::collections::BTreeMap<String, DockPlacement>;

#[derive(Debug, Copy, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockPlacement {
    pub edge: DockEdge,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl PanelGeometry {
    pub fn fit(&self, area: [f64; 4]) -> Self {
        let width = self.width.clamp(240., area[2].max(240.)).min(area[2]);
        let height = self.height.clamp(180., area[3].max(180.)).min(area[3]);
        Self {
            x: self.x.clamp(area[0], area[0] + area[2] - width),
            y: self.y.clamp(area[1], area[1] + area[3] - height),
            width,
            height,
        }
    }
}
impl Default for Workspace {
    fn default() -> Self {
        Self::new(vec![])
    }
}
impl Workspace {
    pub fn new(floating: Vec<String>) -> Self {
        Self {
            version: 1,
            floating,
            geometry: Default::default(),
            dock: Default::default(),
        }
    }
    fn validate(&self) -> Result<(), String> {
        if self.version != 1 || self.floating.len() > 3 {
            return Err("Unsupported workspace".into());
        }
        if self.dock.iter().any(|(panel, placement)| {
            !["scene", "inspector", "timeline"].contains(&panel.as_str())
                || !(72..=600).contains(&placement.size)
        }) {
            return Err("Invalid dock layout".into());
        }
        if self.geometry.len() > 3
            || self.geometry.iter().any(|(key, g)| {
                !["scene", "inspector", "timeline"].contains(&key.as_str())
                    || ![g.x, g.y, g.width, g.height].iter().all(|v| v.is_finite())
                    || g.width <= 0.
                    || g.height <= 0.
            })
        {
            return Err("Invalid panel geometry".into());
        }
        let mut seen = std::collections::HashSet::new();
        if self
            .floating
            .iter()
            .any(|p| !["scene", "inspector", "timeline"].contains(&p.as_str()) || !seen.insert(p))
        {
            return Err("Invalid panel layout".into());
        }
        Ok(())
    }
    // Invalid/unsupported preferences recover to the default docked workspace.
    pub fn load(path: &Path) -> Self {
        let parsed = (|| {
            if std::fs::metadata(path).ok()?.len() > 4096 {
                return None;
            }
            let layout: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
            layout.validate().ok()?;
            Some(layout)
        })();
        parsed.unwrap_or_else(|| Self::new(vec![]))
    }
    // Caller serializes saves; rename publishes a complete file, never partial JSON.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        self.validate()?;
        let parent = path.parent().ok_or("No workspace directory")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let temporary = path.with_extension("json.tmp");
        let result = (|| {
            let mut file = std::fs::File::create(&temporary).map_err(|e| e.to_string())?;
            file.write_all(&serde_json::to_vec(self).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            std::fs::rename(&temporary, path).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_layout_roundtrips_and_rejects_invalid_sizes() {
        let mut layout: Workspace = serde_json::from_str(r#"{"version":1,"floating":[]}"#).unwrap();
        assert!(layout.dock.is_empty());
        for panel in ["scene", "inspector"] {
            layout.dock.insert(
                panel.into(),
                DockPlacement {
                    edge: DockEdge::Top,
                    size: 180,
                },
            );
        }
        assert!(layout.validate().is_ok());
        let parsed: Workspace =
            serde_json::from_slice(&serde_json::to_vec(&layout).unwrap()).unwrap();
        assert_eq!(parsed, layout);
        layout.dock.get_mut("scene").unwrap().size = 0;
        assert!(layout.validate().is_err());
    }

    #[test]
    fn geometry_fits_changed_monitor_and_roundtrips() {
        let g = PanelGeometry {
            x: 9000.,
            y: -9000.,
            width: 2000.,
            height: 1200.,
        };
        assert_eq!(
            g.fit([-800., 25., 800., 600.]),
            PanelGeometry {
                x: -800.,
                y: 25.,
                width: 800.,
                height: 600.
            }
        );
        let mut workspace = Workspace::default();
        workspace.geometry.insert("scene".into(), g);
        let parsed: Workspace =
            serde_json::from_slice(&serde_json::to_vec(&workspace).unwrap()).unwrap();
        assert_eq!(parsed, workspace);
        workspace.geometry.get_mut("scene").unwrap().width = f64::NAN;
        assert!(workspace.validate().is_err());
    }
    #[test]
    fn atomic_roundtrip_and_invalid_layout_recovery() {
        let root =
            std::env::temp_dir().join(format!("universal3d-workspace-{}", std::process::id()));
        let path = root.join("layout.json");
        let _ = std::fs::remove_dir_all(&root);
        assert!(Workspace::load(&path).floating.is_empty());
        let valid = Workspace::new(vec!["inspector".into(), "timeline".into()]);
        valid.save(&path).unwrap();
        assert_eq!(Workspace::load(&path), valid);
        assert!(!path.with_extension("json.tmp").exists());
        let invalid = Workspace::new(vec!["scene".into(), "scene".into()]);
        assert!(invalid.save(&path).is_err());
        assert_eq!(Workspace::load(&path), valid);
        for bytes in [
            br#"{"version":2,"floating":[]}"#.as_slice(),
            br#"{"version":1,"floating":["bad"]}"#,
            br#"{"version":1,"floating":["scene","scene"]}"#,
            b"broken",
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(Workspace::load(&path).floating.is_empty());
        }
        std::fs::write(&path, vec![b' '; 4097]).unwrap();
        assert!(Workspace::load(&path).floating.is_empty());
        Workspace::new(vec![]).save(&path).unwrap();
        assert!(Workspace::load(&path).floating.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
