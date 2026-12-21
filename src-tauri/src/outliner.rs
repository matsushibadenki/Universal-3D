use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const INVALID: &str = "Invalid outliner edit / アウトライナの操作が不正です / 大纲视图操作无效";
const MAX_FOLDERS: usize = 1_000;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Object { id: u64 },
    Folder { id: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub item: Item,
    pub parent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Edit {
    Create { name: String },
    Rename { id: u32, name: String },
    SetHidden { id: u32, hidden: bool },
    Dissolve { id: u32 },
    Move { item: Item, target: Destination },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(tag = "position", rename_all = "snake_case")]
pub enum Destination {
    Before { anchor: Item },
    After { anchor: Item },
    Inside { folder: u32 },
    Root,
}

fn is_false(value: &bool) -> bool {
    !*value
}

pub fn hidden_objects(entries: &[Entry]) -> HashSet<u64> {
    if !entries.iter().any(|entry| entry.hidden) {
        return HashSet::new();
    }
    let folders: HashMap<_, _> = entries
        .iter()
        .filter_map(|entry| match entry.item {
            Item::Folder { id } => Some((id, (entry.parent, entry.hidden))),
            Item::Object { .. } => None,
        })
        .collect();
    entries
        .iter()
        .filter_map(|entry| {
            let Item::Object { id } = entry.item else {
                return None;
            };
            let mut parent = entry.parent;
            for _ in 0..MAX_DEPTH {
                let (next, hidden) = *folders.get(&parent?)?;
                if hidden {
                    return Some(id);
                }
                parent = next;
            }
            None
        })
        .collect()
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

pub fn validate(entries: &[Entry], exists: impl Fn(u64) -> bool) -> Result<(), String> {
    if entries.len() > 10_000 + MAX_FOLDERS {
        return Err(INVALID.into());
    }
    let mut seen = HashSet::new();
    let mut folders = HashMap::new();
    for entry in entries {
        if !seen.insert(entry.item) {
            return Err(INVALID.into());
        }
        match entry.item {
            Item::Object { id } if exists(id) && entry.name.is_none() && !entry.hidden => {}
            Item::Folder { id } if id != 0 && entry.name.as_deref().is_some_and(valid_name) => {
                folders.insert(id, entry.parent);
            }
            _ => return Err(INVALID.into()),
        }
    }
    if folders.len() > MAX_FOLDERS {
        return Err(INVALID.into());
    }
    for entry in entries {
        let mut parent = entry.parent;
        // Bounded ancestry catches both cyclic parent chains and excessive nesting.
        for _ in 0..MAX_DEPTH {
            let Some(id) = parent else { break };
            parent = *folders.get(&id).ok_or(INVALID)?;
        }
        if parent.is_some() {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

pub fn apply(
    entries: &mut Vec<Entry>,
    objects: &[crate::document::Object],
    edit: Edit,
) -> Result<(), String> {
    let present: HashSet<_> = entries.iter().map(|entry| entry.item).collect();
    for object in objects {
        let item = Item::Object { id: object.id };
        if !present.contains(&item) {
            entries.push(Entry {
                item,
                parent: None,
                name: None,
                hidden: false,
            });
        }
    }
    let index = |entries: &[Entry], item| {
        entries
            .iter()
            .position(|entry| entry.item == item)
            .ok_or(INVALID)
    };
    match edit {
        Edit::Create { name } => {
            let id = entries
                .iter()
                .filter_map(|entry| match entry.item {
                    Item::Folder { id } => Some(id),
                    Item::Object { .. } => None,
                })
                .max()
                .unwrap_or_default()
                .checked_add(1)
                .ok_or(INVALID)?;
            entries.push(Entry {
                item: Item::Folder { id },
                parent: None,
                name: Some(name.trim().to_owned()),
                hidden: false,
            });
        }
        Edit::Rename { id, name } => {
            let slot = index(entries, Item::Folder { id })?;
            entries[slot].name = Some(name.trim().to_owned());
        }
        Edit::SetHidden { id, hidden } => {
            let slot = index(entries, Item::Folder { id })?;
            entries[slot].hidden = hidden;
        }
        Edit::Dissolve { id } => {
            let slot = index(entries, Item::Folder { id })?;
            let folder = entries.remove(slot);
            let mut children = Vec::new();
            let mut insertion = 0;
            let mut position = 0;
            entries.retain_mut(|entry| {
                let before_folder = position < slot;
                position += 1;
                if entry.parent == Some(id) {
                    entry.parent = folder.parent;
                    children.push(entry.clone());
                    false
                } else {
                    insertion += usize::from(before_folder);
                    true
                }
            });
            entries.splice(insertion..insertion, children);
        }
        Edit::Move { item, target } => {
            if matches!(target, Destination::Before { anchor } | Destination::After { anchor } if anchor == item)
                || matches!((item, target), (Item::Folder { id }, Destination::Inside { folder }) if id == folder)
            {
                return Ok(());
            }
            let source = index(entries, item)?;
            let mut entry = entries.remove(source);
            let destination = match target {
                Destination::Before { anchor } | Destination::After { anchor } => {
                    let slot = index(entries, anchor)?;
                    entry.parent = entries[slot].parent;
                    slot + usize::from(matches!(target, Destination::After { .. }))
                }
                Destination::Inside { folder } => {
                    index(entries, Item::Folder { id: folder })?;
                    entry.parent = Some(folder);
                    entries.len()
                }
                Destination::Root => {
                    entry.parent = None;
                    entries.len()
                }
            };
            entries.insert(destination, entry);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Document, Editor},
        editor::Command,
    };

    #[test]
    fn outliner_order_and_folders_survive_file_roundtrip_and_undo() {
        let mut editor = Editor::new();
        editor
            .execute(Command::Add {
                kind: "cube".into(),
            })
            .unwrap();
        editor
            .edit_outliner(Edit::Create {
                name: "Models".into(),
            })
            .unwrap();
        let cube = Item::Object { id: 1 };
        let other = Item::Object { id: 2 };
        let folder = Item::Folder { id: 1 };
        editor
            .edit_outliner(Edit::Move {
                item: other,
                target: Destination::Before { anchor: cube },
            })
            .unwrap();
        editor
            .edit_outliner(Edit::Move {
                item: cube,
                target: Destination::Inside { folder: 1 },
            })
            .unwrap();
        assert_eq!(
            editor
                .document
                .outliner
                .iter()
                .map(|entry| entry.item)
                .collect::<Vec<_>>(),
            [other, folder, cube]
        );
        assert_eq!(editor.document.objects[0].id, 1);
        assert_eq!(editor.document.outliner[2].parent, Some(1));

        let bytes = editor.document.file_bytes().unwrap();
        let restored: Document = serde_json::from_slice(&bytes).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.version, 14);
        assert_eq!(restored.outliner, editor.document.outliner);

        editor.execute(Command::Select { id: 1 }).unwrap();
        editor.execute(Command::Delete).unwrap();
        assert!(!editor
            .document
            .outliner
            .iter()
            .any(|entry| entry.item == cube));
        editor.undo();
        assert_eq!(editor.document.outliner, restored.outliner);
        editor.redo();
        assert!(!editor
            .document
            .outliner
            .iter()
            .any(|entry| entry.item == cube));
    }

    #[test]
    fn folder_visibility_is_inherited_persisted_and_reversible() {
        let mut editor = Editor::new();
        editor
            .execute(Command::Add {
                kind: "cube".into(),
            })
            .unwrap();
        for name in ["Outer", "Inner"] {
            editor
                .edit_outliner(Edit::Create { name: name.into() })
                .unwrap();
        }
        for (item, folder) in [
            (Item::Folder { id: 2 }, 1),
            (Item::Object { id: 1 }, 2),
            (Item::Object { id: 2 }, 2),
        ] {
            editor
                .edit_outliner(Edit::Move {
                    item,
                    target: Destination::Inside { folder },
                })
                .unwrap();
        }
        let mut second = editor.document.objects[1].clone();
        second.visible = false;
        editor.execute(Command::Update { object: second }).unwrap();
        let is_visible = |editor: &Editor, index| {
            editor
                .document
                .object_visible(&editor.document.objects[index])
        };
        editor
            .edit_outliner(Edit::SetHidden {
                id: 1,
                hidden: true,
            })
            .unwrap();
        assert!(!is_visible(&editor, 0));
        assert!(editor.document.objects[0].visible);
        assert!(matches!(
            editor.render_changes.back(),
            Some((_, crate::document::RenderChange::Objects(ids))) if ids.contains(&1)
        ));
        let scene = crate::render_scene::RenderScene::capture(&editor)
            .unwrap()
            .into_info();
        assert_eq!(scene.instance_count, 0);

        let mut saved: Document =
            serde_json::from_slice(&editor.document.file_bytes().unwrap()).unwrap();
        assert_eq!(saved.version, 15);
        saved.validate().unwrap();
        saved.refresh_outliner_visibility();
        assert!(!saved.object_visible(&saved.objects[0]));

        editor.undo();
        assert!(is_visible(&editor, 0));
        assert!(!is_visible(&editor, 1));
        editor.redo();
        assert!(!is_visible(&editor, 0));
        editor
            .edit_outliner(Edit::Move {
                item: Item::Object { id: 1 },
                target: Destination::Root,
            })
            .unwrap();
        assert!(is_visible(&editor, 0));
        editor.undo();
        assert!(!is_visible(&editor, 0));
    }

    #[test]
    fn outliner_rejects_cyclic_movement_and_dissolves_with_order_preserved() {
        let mut editor = Editor::new();
        editor
            .edit_outliner(Edit::Create {
                name: "Outer".into(),
            })
            .unwrap();
        editor
            .edit_outliner(Edit::Create {
                name: "Inner".into(),
            })
            .unwrap();
        let inner = Item::Folder { id: 2 };
        editor
            .edit_outliner(Edit::Move {
                item: inner,
                target: Destination::Inside { folder: 1 },
            })
            .unwrap();
        let snapshot = editor.document.outliner.clone();
        assert!(editor
            .edit_outliner(Edit::Move {
                item: Item::Folder { id: 1 },
                target: Destination::Inside { folder: 2 },
            })
            .is_err());
        assert_eq!(editor.document.outliner, snapshot);

        editor.edit_outliner(Edit::Dissolve { id: 1 }).unwrap();
        assert_eq!(editor.document.outliner[1].item, inner);
        assert_eq!(editor.document.outliner[1].parent, None);
        editor.undo();
        assert_eq!(editor.document.outliner, snapshot);
    }
}
