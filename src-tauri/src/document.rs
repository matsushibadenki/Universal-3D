use crate::render_scene::RenderConfiguration;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Object {
    pub id: u64,
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    #[serde(default)]
    pub shear: [f32; 3],
    pub visible: bool,
    pub mirror: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<crate::modifier::Modifier>,
    #[serde(skip)]
    pub resolved_visibility: Option<bool>,
    #[serde(skip)]
    pub derived_mesh: Option<std::sync::Arc<crate::mesh::Mesh>>,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Document {
    pub version: u32,
    #[serde(default, skip_serializing)]
    pub render: Arc<RenderConfiguration>,
    pub objects: Vec<Object>,
    pub selected: Option<u64>,
    #[serde(default, skip_serializing_if = "outliner_empty")]
    pub outliner: Arc<Vec<crate::outliner::Entry>>,
    #[serde(skip)]
    pub(crate) folder_hidden: Arc<HashSet<u64>>,
    #[serde(default, skip_serializing)]
    pub meshes: std::collections::BTreeMap<String, std::sync::Arc<crate::mesh::Mesh>>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: 2,
            render: Default::default(),
            objects: vec![Object {
                id: 1,
                name: "Cube".into(),
                kind: "cube".into(),
                mesh_id: None,
                position: [0.; 3],
                rotation: [0.; 3],
                scale: [1.; 3],
                shear: [0.; 3],
                visible: true,
                mirror: false,
                modifiers: Vec::new(),
                resolved_visibility: None,
                derived_mesh: None,
            }],
            selected: Some(1),
            outliner: Default::default(),
            folder_hidden: Default::default(),
            meshes: Default::default(),
        }
    }
}
fn outliner_empty(entries: &Arc<Vec<crate::outliner::Entry>>) -> bool {
    entries.is_empty()
}

#[derive(Serialize)]
pub struct DocumentFile<'a> {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    render: Option<&'a RenderConfiguration>,
    objects: &'a [Object],
    selected: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outliner: &'a Vec<crate::outliner::Entry>,
    meshes: &'a std::collections::BTreeMap<String, std::sync::Arc<crate::mesh::Mesh>>,
}
impl Document {
    pub fn object_visible(&self, object: &Object) -> bool {
        object.evaluated_visibility() && !self.folder_hidden.contains(&object.id)
    }

    pub(crate) fn refresh_outliner_visibility(&mut self) -> Vec<u64> {
        let hidden = crate::outliner::hidden_objects(&self.outliner);
        if *self.folder_hidden == hidden {
            return Vec::new();
        }
        let changed = self
            .folder_hidden
            .symmetric_difference(&hidden)
            .copied()
            .collect();
        self.folder_hidden = Arc::new(hidden);
        changed
    }

    pub fn refresh_modifier_outputs(&mut self) -> Result<Vec<u64>, String> {
        let mut changed = Vec::new();
        if !self
            .objects
            .iter()
            .any(|o| o.has_modifier_source() || o.resolved_visibility.is_some())
        {
            return Ok(changed);
        }
        let outputs = crate::modifier::resolve(self.objects.iter())?;
        for object in &mut self.objects {
            let next = object
                .has_modifier_source()
                .then(|| outputs[&object.id].visible);
            if object.resolved_visibility != next {
                object.resolved_visibility = next;
                changed.push(object.id);
            }
        }
        Ok(changed)
    }

    pub fn file(&self) -> DocumentFile<'_> {
        DocumentFile {
            render: (*self.render != RenderConfiguration::default())
                .then_some(self.render.as_ref()),
            version: if self.outliner.iter().any(|entry| entry.hidden) {
                15
            } else if !self.outliner.is_empty() {
                14
            } else if !self.render.material_graphs.is_empty()
                || self
                    .render
                    .materials
                    .values()
                    .any(|material| material.has_sss_settings())
            {
                13
            } else if self.render.lights.values().any(|light| light.group != 0)
                || self
                    .render
                    .environment
                    .as_ref()
                    .is_some_and(|image| image.group != 0)
            {
                12
            } else if !self.render.settings.adaptive_sampling {
                11
            } else if self.render.environment.is_some() {
                10
            } else if self
                .render
                .lights
                .values()
                .any(|light| light.area.is_some())
            {
                9
            } else if *self.render != RenderConfiguration::default() {
                8
            } else if self
                .objects
                .iter()
                .any(|object| object.mesh_id.is_some() && object.has_subdivision())
            {
                7
            } else if self.objects.iter().any(Object::has_subdivision) {
                6
            } else if self.objects.iter().any(Object::has_modifier_source) {
                5
            } else if self
                .objects
                .iter()
                .any(|object| !object.modifiers.is_empty())
            {
                4
            } else if self.meshes.is_empty() {
                2
            } else {
                3
            },
            objects: &self.objects,
            selected: self.selected,
            outliner: &self.outliner,
            meshes: &self.meshes,
        }
    }
    // Mesh documents use version 3. Legacy primitive/shear documents remain readable.
    #[cfg(test)]
    pub fn file_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&self.file())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_context(None, None)
    }
    pub fn validate_with_task(&self, task: &crate::load_task::Task) -> Result<(), String> {
        self.validate_context(Some(task), Some(task.cancel_flag()))
    }
    pub fn validate_cancellable(
        &self,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        self.validate_context(None, cancel)
    }
    fn validate_context(
        &self,
        task: Option<&crate::load_task::Task>,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        crate::snapping::check_cancel(cancel)?;
        if let Some(task) = task {
            task.progress(crate::load_task::Phase::Validate, 0, self.meshes.len())?;
        }
        if !matches!(self.version, 1..=15) || self.objects.len() > 10000 {
            return Err("Unsupported document version or too many objects".into());
        }
        if self.meshes.len() > 1000
            || self
                .meshes
                .values()
                .map(|m| m.triangles.len())
                .sum::<usize>()
                > crate::mesh::MAX_TRIANGLES
        {
            return Err("Document exceeds mesh budget".into());
        }
        for (position, (id, mesh)) in self.meshes.iter().enumerate() {
            crate::snapping::check_cancel(cancel)?;
            if id.len() > 128 {
                return Err("Invalid mesh ID".into());
            }
            if cancel.is_some() {
                mesh.validate_cancellable(cancel)?;
            } else {
                mesh.validate()?;
            }
            if let Some(task) = task {
                task.progress(
                    crate::load_task::Phase::Validate,
                    position + 1,
                    self.meshes.len(),
                )?;
            }
        }
        let mut ids = std::collections::HashSet::new();
        for (position, o) in self.objects.iter().enumerate() {
            if position.is_multiple_of(128) {
                crate::snapping::check_cancel(cancel)?;
            }
            o.validate()?;
            self.validate_mesh_reference(o)?;
            if !ids.insert(o.id) {
                return Err("Duplicate object ID".into());
            }
        }
        if self.objects.iter().any(Object::has_modifier_source) {
            crate::modifier::resolve(self.objects.iter())?;
        }
        crate::outliner::validate(&self.outliner, |id| ids.contains(&id))?;
        self.render.validate(|id| ids.contains(&id))?;
        if self.selected.is_some_and(|id| !ids.contains(&id)) {
            return Err("Invalid selection".into());
        }
        crate::snapping::check_cancel(cancel)
    }
}
impl Document {
    pub fn evaluated_mesh<'a>(
        &'a self,
        object: &'a Object,
    ) -> Option<&'a std::sync::Arc<crate::mesh::Mesh>> {
        match &object.mesh_id {
            Some(id) => object.derived_mesh.as_ref().or_else(|| self.meshes.get(id)),
            None if object.subdivided() => {
                Some(crate::renderer::subdivided_primitive(&object.kind))
            }
            None => None,
        }
    }

    fn derive_mesh(
        meshes: &std::collections::BTreeMap<String, std::sync::Arc<crate::mesh::Mesh>>,
        object: &mut Object,
    ) -> Result<(), String> {
        object.derived_mesh = match &object.mesh_id {
            Some(id) if object.subdivided() => Some(crate::mesh::derived_subdivision(
                meshes.get(id).ok_or("Missing mesh asset")?,
            )?),
            _ => None,
        };
        Ok(())
    }

    pub fn prepare_derived_meshes(
        &mut self,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        for object in &mut self.objects {
            crate::snapping::check_cancel(cancel)?;
            Self::derive_mesh(&self.meshes, object)?;
        }
        Ok(())
    }

    pub fn validate_mesh_reference(&self, object: &Object) -> Result<(), String> {
        if object
            .mesh_id
            .as_ref()
            .is_some_and(|id| !self.meshes.contains_key(id))
        {
            return Err("Missing mesh asset".into());
        }
        Ok(())
    }
}
impl Object {
    fn modifier_output(&self) -> crate::modifier::Output {
        crate::modifier::Graph {
            source: crate::modifier::Output {
                mirror: self.mirror,
                visible: self.visible,
            },
            stages: &self.modifiers,
        }
        .evaluate()
    }

    fn has_subdivision(&self) -> bool {
        self.modifiers
            .iter()
            .any(|stage| stage.channel == crate::modifier::Channel::Subdivision)
    }

    pub fn subdivided(&self) -> bool {
        self.modifiers
            .iter()
            .rev()
            .find(|stage| stage.enabled && stage.channel == crate::modifier::Channel::Subdivision)
            .is_some_and(|stage| stage.value)
    }

    pub fn uses_mesh_asset(&self) -> bool {
        self.mesh_id.is_some() || self.subdivided()
    }

    fn has_modifier_source(&self) -> bool {
        self.modifiers.iter().any(|stage| stage.source_id.is_some())
    }

    pub fn evaluated_mirror(&self) -> bool {
        self.modifier_output().mirror
    }

    pub fn evaluated_visibility(&self) -> bool {
        self.resolved_visibility
            .unwrap_or_else(|| self.modifier_output().visible)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.modifiers.iter().any(|stage| {
            stage.source_id.is_some() && stage.channel != crate::modifier::Channel::Visibility
        }) {
            return Err("Only visibility modifiers accept a source".into());
        }
        if self.modifiers.len() > crate::modifier::MAX_MODIFIERS {
            return Err("Too many modifiers / モディファイアが多すぎます / 修改器过多".into());
        }

        if self.id == 0
            || self.id > 9_007_199_254_740_991
            || !["cube", "sphere", "plane", "mesh"].contains(&self.kind.as_str())
            || (self.kind == "mesh") != self.mesh_id.is_some()
            || self
                .mesh_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 128)
            || self.name.len() > 256
            || self
                .position
                .iter()
                .chain(&self.rotation)
                .chain(&self.scale)
                .chain(&self.shear)
                .any(|v| !v.is_finite() || v.abs() > 10000.)
            || self.scale.iter().any(|v| v.abs() < 0.001)
        {
            return Err("Invalid object data".into());
        }
        Ok(())
    }
}
#[derive(Clone, Serialize)]
pub struct DocumentPatch {
    pub start: usize,
    pub remove: usize,
    pub objects: Vec<Object>,
}
// A reversible splice preserves ordering while retaining only the changed span.
// Single-object edits keep two objects, independent of document size.
pub struct HistoryEntry {
    start: usize,
    before: Vec<Object>,
    after: Vec<Object>,
    before_selected: Option<u64>,
    after_selected: Option<u64>,
    render: Option<[Arc<RenderConfiguration>; 2]>,
    outliner: Option<[Arc<Vec<crate::outliner::Entry>>; 2]>,
}
impl HistoryEntry {
    #[cfg(test)]
    fn between(before: &Document, after: &Document) -> Self {
        let start = before
            .objects
            .iter()
            .zip(&after.objects)
            .take_while(|(a, b)| a == b)
            .count();
        let tail = before.objects[start..]
            .iter()
            .rev()
            .zip(after.objects[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Self {
            start,
            before: before.objects[start..before.objects.len() - tail].to_vec(),
            after: after.objects[start..after.objects.len() - tail].to_vec(),
            before_selected: before.selected,
            after_selected: after.selected,
            render: (before.render != after.render)
                .then(|| [before.render.clone(), after.render.clone()]),
            outliner: (before.outliner != after.outliner)
                .then(|| [before.outliner.clone(), after.outliner.clone()]),
        }
    }
    fn apply(&self, document: &mut Document, forward: bool) {
        let (remove, insert, selected) = if forward {
            (&self.before, &self.after, self.after_selected)
        } else {
            (&self.after, &self.before, self.before_selected)
        };
        document.objects.splice(
            self.start..self.start + remove.len(),
            insert.iter().cloned(),
        );
        document.selected = selected;
        if let Some(render) = &self.render {
            document.render = render[usize::from(forward)].clone();
        }
    }
}
#[derive(Clone)]
pub enum RenderChange {
    Reset,
    Objects(Vec<u64>),
}
#[derive(Default)]
pub struct Editor {
    pub document: Document,
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub dirty: bool,
    pub document_epoch: u64,
    pub content_revision: u64,
    pub path: Option<std::path::PathBuf>,
    pub file_version: Option<crate::persistence::FileVersion>,
    pub floating: Vec<String>,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub camera_target: [f32; 3],
    pub tool: crate::gizmo::Tool,
    pub transform_settings: crate::gizmo::Settings,
    pub transform_drag: Option<crate::gizmo::TransformDrag>,
    pub vertex_cache: std::cell::RefCell<crate::snapping::VertexCache>,
    pub frame: u32,
    pub revision: u64,
    object_edit_revisions: HashMap<u64, u64>,
    edit_reset_revision: u64,
    render_edit_revision: u64,
    outliner_edit_revision: u64,
    modifier_dependents: crate::modifier::Dependents,
    pub pending: Vec<DocumentPatch>,
    pub pending_reset: bool,
    pub pending_outliner: bool,
    pub render_revision: u64,
    pub render_changes: VecDeque<(u64, RenderChange)>,
    indices: HashMap<u64, usize>,
    indexed_len: usize,
    ordered_ids: BTreeSet<u64>,
}
impl Editor {
    pub fn new() -> Self {
        let mut editor = Self {
            yaw: 0.7,
            pitch: 0.45,
            distance: 7.,
            frame: 1,
            ..Default::default()
        };
        editor.reindex();
        editor
    }
    fn reindex(&mut self) {
        self.indices = self
            .document
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        self.indexed_len = self.document.objects.len();
        self.ordered_ids = self.indices.keys().copied().collect();
    }
    pub fn object_index(&mut self, id: u64) -> Option<usize> {
        if self.indexed_len != self.document.objects.len() {
            self.reindex();
        }
        self.indices.get(&id).copied()
    }
    pub fn indexed_object(&self, id: u64) -> Option<(usize, &Object)> {
        self.indices
            .get(&id)
            .map(|&index| (index, &self.document.objects[index]))
    }
    pub fn next_id(&mut self) -> Result<u64, String> {
        if self.indexed_len != self.document.objects.len() {
            self.reindex();
        }
        self.ordered_ids
            .last()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .filter(|id| *id <= 9_007_199_254_740_991)
            .ok_or("Object ID limit reached".into())
    }
    fn changed(&mut self, change: RenderChange) {
        self.render_revision += 1;
        self.render_changes
            .push_back((self.render_revision, change));
        if self.render_changes.len() > 128 {
            self.render_changes.pop_front();
        }
    }
    pub fn check_object_edit(&self, base: Option<u64>, id: Option<u64>) -> Result<(), String> {
        if base.is_some_and(|base| {
            base <= self.revision
                && base >= self.edit_reset_revision
                && id.is_none_or(|id| {
                    self.indices.contains_key(&id)
                        && self
                            .object_edit_revisions
                            .get(&id)
                            .is_none_or(|&changed| base >= changed)
                })
        }) {
            Ok(())
        } else {
            Err("Object changed. Review the latest value and try again / オブジェクトが変更されました。最新の値を確認してやり直してください / 对象已更改，请确认最新值后重试".into())
        }
    }
    pub fn render_configuration_revision(&self) -> u64 {
        self.edit_reset_revision.max(self.render_edit_revision)
    }

    pub fn check_render_edit(&self, base: Option<u64>) -> Result<(), String> {
        self.check_object_edit(
            base.filter(|&revision| revision >= self.render_edit_revision),
            None,
        )
    }

    pub fn invalidate_document(&mut self) {
        self.object_edit_revisions.clear();
        self.edit_reset_revision = self.revision + 1;
        self.reindex();
        self.modifier_dependents = Default::default();
        for object in &self.document.objects {
            self.modifier_dependents.insert(object);
        }
        let _ = self.document.refresh_modifier_outputs();
        self.document.refresh_outliner_visibility();
        self.changed(RenderChange::Reset);
    }
    pub fn select(&mut self, selected: Option<u64>) {
        if self.document.selected != selected {
            let ids = self.document.selected.into_iter().chain(selected).collect();
            self.document.selected = selected;
            self.changed(RenderChange::Objects(ids));
        }
    }
    pub fn check_outliner_edit(&self, base: Option<u64>) -> Result<(), String> {
        self.check_object_edit(
            base.filter(|&revision| revision >= self.outliner_edit_revision),
            None,
        )
    }

    pub fn edit_outliner(&mut self, edit: crate::outliner::Edit) -> Result<(), String> {
        let mut next = (*self.document.outliner).clone();
        crate::outliner::apply(&mut next, &self.document.objects, edit)?;
        crate::outliner::validate(&next, |id| self.indices.contains_key(&id))?;
        if next == *self.document.outliner {
            return Ok(());
        }
        let entry = HistoryEntry {
            start: 0,
            before: vec![],
            after: vec![],
            before_selected: self.document.selected,
            after_selected: self.document.selected,
            render: None,
            outliner: Some([self.document.outliner.clone(), Arc::new(next)]),
        };
        self.apply_entry(&entry, true);
        self.record(entry);
        Ok(())
    }

    fn apply_entry(&mut self, entry: &HistoryEntry, forward: bool) {
        let mut hidden_changes = Vec::new();
        if let Some(outliner) = &entry.outliner {
            self.document.outliner = outliner[usize::from(forward)].clone();
            hidden_changes = self.document.refresh_outliner_visibility();
            self.pending_outliner = true;
            self.outliner_edit_revision = self.revision + 1;
            if entry.before.is_empty() && entry.after.is_empty() && entry.render.is_none() {
                if !hidden_changes.is_empty() {
                    self.changed(RenderChange::Objects(hidden_changes));
                }
                return;
            }
        }
        if !entry
            .before
            .iter()
            .map(|object| object.id)
            .eq(entry.after.iter().map(|object| object.id))
        {
            self.outliner_edit_revision = self.revision + 1;
        }
        if entry.render.is_some() {
            self.render_edit_revision = self.revision + 1;
            if entry.before.is_empty() && entry.after.is_empty() {
                self.document.render = entry.render.as_ref().unwrap()[usize::from(forward)].clone();
                return;
            }
        }
        let (before, after, selected) = if forward {
            (&entry.before, &entry.after, entry.after_selected)
        } else {
            (&entry.after, &entry.before, entry.before_selected)
        };
        let mut ids: Vec<_> = before
            .iter()
            .chain(after)
            .map(|o| o.id)
            .chain(
                self.document
                    .selected
                    .filter(|_| self.document.selected != selected),
            )
            .chain(selected.filter(|_| self.document.selected != selected))
            .collect();
        ids.extend(hidden_changes);
        let shifted = before.len() != after.len();
        for object in before {
            self.modifier_dependents.remove(object);
            self.indices.remove(&object.id);
            self.object_edit_revisions.remove(&object.id);
            self.ordered_ids.remove(&object.id);
        }
        entry.apply(&mut self.document, forward);
        // Vec ordering is retained: only positions at/after a length-changing splice shift.
        let end = if shifted {
            self.document.objects.len()
        } else {
            entry.start + after.len()
        };
        for index in entry.start..end {
            let id = self.document.objects[index].id;
            self.indices.insert(id, index);
        }
        for object in after {
            self.modifier_dependents.insert(object);
            self.ordered_ids.insert(object.id);
            self.object_edit_revisions
                .insert(object.id, self.revision + 1);
        }
        self.indexed_len = self.document.objects.len();
        if !self.modifier_dependents.is_empty() {
            ids.extend(self.modifier_dependents.refresh(
                &mut self.document.objects,
                &self.indices,
                after.iter().map(|object| object.id),
            ));
        }
        self.changed(RenderChange::Objects(ids));
    }
    // Validated local splice. Only changed objects are cloned for history/notification.
    pub fn edit_span(
        &mut self,
        start: usize,
        remove: usize,
        mut objects: Vec<Object>,
        selected: Option<u64>,
    ) -> Result<(), String> {
        if start > self.document.objects.len()
            || remove > self.document.objects.len() - start
            || self.document.objects.len() - remove + objects.len() > 10000
        {
            return Err("Invalid edit range".into());
        }
        for object in &objects {
            object.validate()?;
            self.document.validate_mesh_reference(object)?;
        }
        if self.indexed_len != self.document.objects.len() {
            self.reindex();
        }
        let ids: std::collections::HashSet<u64> = objects.iter().map(|o| o.id).collect();
        if ids.len() != objects.len()
            || objects.iter().any(|o| {
                self.indices
                    .get(&o.id)
                    .is_some_and(|i| !(start..start + remove).contains(i))
            })
        {
            return Err("Duplicate object ID".into());
        }
        if selected.is_some_and(|id| {
            !ids.contains(&id)
                && !self
                    .indices
                    .get(&id)
                    .is_some_and(|i| !(start..start + remove).contains(i))
        }) {
            return Err("Invalid selection".into());
        }
        for object in &mut objects {
            Document::derive_mesh(&self.document.meshes, object)?;
            object.resolved_visibility = self
                .indexed_object(object.id)
                .and_then(|(_, current)| current.resolved_visibility)
                .filter(|_| object.has_modifier_source());
        }
        let before = &self.document.objects[start..start + remove];
        let topology_changed = before.len() != objects.len()
            || before.iter().zip(&objects).any(|(old, new)| {
                old.id != new.id || crate::modifier::sources(old).ne(crate::modifier::sources(new))
            });
        if topology_changed
            && (!self.modifier_dependents.is_empty()
                || objects.iter().any(Object::has_modifier_source))
        {
            crate::modifier::resolve(
                self.document.objects[..start]
                    .iter()
                    .chain(objects.iter())
                    .chain(self.document.objects[start + remove..].iter()),
            )?;
        }
        if self.document.objects[start..start + remove] == objects
            && self.document.selected == selected
        {
            return Ok(());
        }
        let mut render = None;
        if before.iter().any(|object| {
            !ids.contains(&object.id) && self.document.render.assignments.contains_key(&object.id)
        }) {
            let mut next = (*self.document.render).clone();
            for object in before.iter().filter(|object| !ids.contains(&object.id)) {
                next.assignments.remove(&object.id);
            }
            render = Some([self.document.render.clone(), Arc::new(next)]);
        }
        let outliner = if !self.document.outliner.is_empty() {
            let removed: std::collections::HashSet<_> = before
                .iter()
                .filter(|object| !ids.contains(&object.id))
                .map(|object| object.id)
                .collect();
            if !removed.is_empty() && self.document.outliner.iter().any(|entry| {
                matches!(entry.item, crate::outliner::Item::Object { id } if removed.contains(&id))
            }) {
                let mut next = (*self.document.outliner).clone();
                next.retain(|entry| {
                    !matches!(entry.item, crate::outliner::Item::Object { id } if removed.contains(&id))
                });
                Some([self.document.outliner.clone(), Arc::new(next)])
            } else {
                None
            }
        } else {
            None
        };
        let entry = HistoryEntry {
            start,
            before: self.document.objects[start..start + remove].to_vec(),
            after: objects,
            before_selected: self.document.selected,
            after_selected: selected,
            render,
            outliner,
        };
        self.apply_entry(&entry, true);
        self.pending.push(DocumentPatch {
            start,
            remove,
            objects: entry.after.clone(),
        });
        self.record(entry);
        Ok(())
    }
    pub fn ensure_not_dragging(&self) -> Result<(), String> {
        if self.transform_drag.is_some() {
            Err("Finish or cancel the transform before editing / 変形を確定または取消してください / 请先完成或取消变换".into())
        } else {
            Ok(())
        }
    }
    pub fn preview_transform(&mut self, object: Object) {
        let (index, current) = self
            .indexed_object(object.id)
            .expect("Transform owns its selected object");
        if *current == object {
            return;
        }
        let id = object.id;
        self.document.objects[index] = object.clone();
        self.object_edit_revisions.insert(id, self.revision + 1);
        self.pending.push(DocumentPatch {
            start: index,
            remove: 1,
            objects: vec![object],
        });
        self.changed(RenderChange::Objects(vec![id]));
        self.dirty = true;
    }
    pub fn finish_transform(&mut self, cancel: bool) -> bool {
        let Some(drag) = self.transform_drag.take() else {
            return false;
        };
        let (index, current) = self
            .indexed_object(drag.before.id)
            .expect("Transform owns its selected object");
        if cancel {
            self.preview_transform(drag.before);
            self.dirty = drag.dirty_before;
        } else if *current != drag.before {
            let entry = HistoryEntry {
                start: index,
                before: vec![drag.before],
                after: vec![current.clone()],
                before_selected: self.document.selected,
                after_selected: self.document.selected,
                render: None,
                outliner: None,
            };
            self.record(entry);
        } else {
            self.dirty = drag.dirty_before;
        }
        true
    }
    pub fn set_render_configuration(
        &mut self,
        configuration: RenderConfiguration,
    ) -> Result<(), String> {
        configuration.validate(|id| self.indexed_object(id).is_some())?;
        if *self.document.render == configuration {
            return Ok(());
        }
        let entry = HistoryEntry {
            start: 0,
            before: Vec::new(),
            after: Vec::new(),
            before_selected: self.document.selected,
            after_selected: self.document.selected,
            render: Some([self.document.render.clone(), Arc::new(configuration)]),
            outliner: None,
        };
        self.apply_entry(&entry, true);
        self.record(entry);
        Ok(())
    }

    fn record(&mut self, entry: HistoryEntry) {
        self.content_revision += 1;
        self.undo.push(entry);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }
    #[cfg(test)]
    pub fn commit(&mut self, next: Document) -> Result<(), String> {
        next.validate()?;
        if next != self.document {
            let entry = HistoryEntry::between(&self.document, &next);
            self.pending.push(DocumentPatch {
                start: entry.start,
                remove: entry.before.len(),
                objects: entry.after.clone(),
            });
            self.pending_outliner |= entry.outliner.is_some();
            self.document = next;
            self.invalidate_document();
            self.record(entry);
        }
        Ok(())
    }
    pub fn undo(&mut self) {
        if let Some(mut entry) = self.undo.pop() {
            self.content_revision += 1;
            // Selection is UI state and can change between history operations.
            entry.after_selected = self.document.selected;
            self.apply_entry(&entry, false);
            if !entry.after.is_empty() || !entry.before.is_empty() {
                self.pending.push(DocumentPatch {
                    start: entry.start,
                    remove: entry.after.len(),
                    objects: entry.before.clone(),
                });
            }
            self.redo.push(entry);
            self.dirty = true;
        }
    }
    pub fn redo(&mut self) {
        if let Some(mut entry) = self.redo.pop() {
            self.content_revision += 1;
            entry.before_selected = self.document.selected;
            self.apply_entry(&entry, true);
            if !entry.after.is_empty() || !entry.before.is_empty() {
                self.pending.push(DocumentPatch {
                    start: entry.start,
                    remove: entry.before.len(),
                    objects: entry.after.clone(),
                });
            }
            self.undo.push(entry);
            self.dirty = true;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_modifiers_propagate_and_reject_invalid_edits_atomically() {
        use crate::modifier::{Channel, Modifier};
        let mut editor = Editor::new();
        let mut source = editor.document.objects[0].clone();
        let mut target = source.clone();
        target.id = 2;
        target.modifiers.push(Modifier {
            channel: Channel::Visibility,
            value: true,
            enabled: true,
            source_id: Some(source.id),
        });
        let mut leaf = target.clone();
        leaf.id = 3;
        leaf.modifiers[0].source_id = Some(target.id);
        editor
            .edit_span(1, 0, vec![target.clone(), leaf], Some(2))
            .unwrap();

        source.visible = false;
        editor
            .edit_span(0, 1, vec![source.clone()], Some(2))
            .unwrap();
        assert!(!editor.document.objects[2].evaluated_visibility());
        assert!(
            matches!(editor.render_changes.back(), Some((_, RenderChange::Objects(ids))) if ids.contains(&3))
        );
        editor.undo();
        assert!(editor.document.objects[2].evaluated_visibility());
        editor.redo();
        assert!(!editor.document.objects[2].evaluated_visibility());

        let before = editor.document.clone();
        source.modifiers = target.modifiers;
        source.modifiers[0].source_id = Some(3);
        assert!(editor.edit_span(0, 1, vec![source], Some(2)).is_err());
        assert!(editor.edit_span(0, 1, vec![], Some(2)).is_err());
        assert_eq!(editor.document, before);

        let mut loaded: Document = serde_json::from_slice(&before.file_bytes().unwrap()).unwrap();
        assert_eq!(loaded.version, 5);
        loaded.validate().unwrap();
        loaded.refresh_modifier_outputs().unwrap();
        assert!(!loaded.objects[2].evaluated_visibility());
    }

    #[test]
    fn stale_object_edits_are_fenced_independently_of_unrelated_changes() {
        let mut editor = Editor::new();
        let original = editor.document.objects[0].clone();
        let mut other = original.clone();
        other.id += 1;
        editor
            .edit_span(1, 0, vec![other.clone()], Some(other.id))
            .unwrap();
        editor.revision = 1;
        let mut updated = original.clone();
        updated.name = "newer".into();
        editor
            .edit_span(0, 1, vec![updated], Some(other.id))
            .unwrap();
        assert!(editor
            .check_object_edit(Some(1), Some(original.id))
            .is_err());
        assert!(editor.check_object_edit(Some(1), Some(other.id)).is_ok());
        editor.revision = 2;
        assert!(editor.check_object_edit(Some(2), Some(original.id)).is_ok());
        editor.undo();
        assert!(editor
            .check_object_edit(Some(2), Some(original.id))
            .is_err());
        editor.revision = 3;
        editor.edit_span(0, 1, vec![], Some(other.id)).unwrap();
        assert!(editor
            .check_object_edit(Some(3), Some(original.id))
            .is_err());
        editor.undo();
        assert!(editor
            .check_object_edit(Some(3), Some(original.id))
            .is_err());
        editor.revision = 4;
        editor.invalidate_document();
        assert!(editor.check_object_edit(Some(4), Some(other.id)).is_err());
    }

    #[test]
    fn document_validation_reports_mesh_progress_and_cancel_is_read_only() {
        let mut editor = Editor::new();
        editor.import_usd(crate::usd::tests::fixture()).unwrap();
        let document = editor.document.clone();
        let stamp = editor.stamp();
        let history = (editor.undo.len(), editor.redo.len(), editor.dirty);
        let tasks = crate::load_task::Tasks::default();
        let guard = tasks.begin(crate::load_task::Kind::Open).unwrap();
        document.validate_with_task(&guard.task).unwrap();
        let progress = tasks.snapshot().unwrap();
        assert_eq!(progress.phase, crate::load_task::Phase::Validate);
        assert_eq!((progress.completed, progress.total), (1, 1));
        tasks.cancel(&progress.id);
        assert_eq!(
            document.validate_with_task(&guard.task).unwrap_err(),
            "LOAD_CANCELLED"
        );
        assert_eq!(editor.document, document);
        assert_eq!(editor.stamp(), stamp);
        assert_eq!(
            (editor.undo.len(), editor.redo.len(), editor.dirty),
            history
        );
        assert!(document.validate().is_ok());
    }
    #[test]
    fn splices_restore_insert_delete_reorder_and_selection() {
        let mut e = Editor::new();
        let mut states = vec![e.document.clone()];
        for id in 2..=5 {
            let mut next = e.document.clone();
            let mut object = next.objects[0].clone();
            object.id = id;
            next.objects.insert(0, object);
            next.selected = Some(id);
            e.commit(next).unwrap();
            states.push(e.document.clone());
        }
        let mut next = e.document.clone();
        next.objects.reverse();
        e.commit(next).unwrap();
        states.push(e.document.clone());
        let mut next = e.document.clone();
        next.objects.remove(2);
        e.commit(next).unwrap();
        states.push(e.document.clone());
        let mut next = e.document.clone();
        next.objects.clear();
        next.selected = None;
        e.commit(next).unwrap();
        states.push(e.document.clone());
        for expected in states.iter().rev().skip(1) {
            e.undo();
            assert_eq!(&e.document, expected);
            e.document.validate().unwrap();
        }
        for expected in states.iter().skip(1) {
            e.redo();
            assert_eq!(&e.document, expected);
            e.document.validate().unwrap();
        }
    }
    #[test]
    fn selection_between_undo_redo_matches_snapshot_behavior() {
        let mut e = Editor::new();
        let mut next = e.document.clone();
        let mut object = next.objects[0].clone();
        object.id = 2;
        next.objects.push(object);
        next.selected = Some(2);
        e.commit(next).unwrap();
        e.document.selected = Some(1);
        e.undo();
        assert_eq!(e.document.selected, Some(1));
        e.redo();
        assert_eq!(e.document.selected, Some(1));
        e.document.selected = Some(2);
        let mut next = e.document.clone();
        next.objects[0].name = "Edited".into();
        e.commit(next).unwrap();
        e.document.selected = Some(1);
        e.undo();
        assert_eq!(e.document.selected, Some(2));
        e.document.selected = None;
        e.redo();
        assert_eq!(e.document.selected, Some(1));
        e.undo();
        assert_eq!(e.document.selected, None);
    }
    #[test]
    fn no_op_invalid_edit_and_history_limit_preserve_contract() {
        let mut e = Editor::new();
        for step in 1..=125 {
            let mut next = e.document.clone();
            next.objects[0].position[0] = step as f32;
            e.commit(next).unwrap();
        }
        assert_eq!(e.undo.len(), 100);
        for _ in 0..100 {
            e.undo();
        }
        assert_eq!(e.document.objects[0].position[0], 5.);
        let count = e.redo.len();
        e.commit(e.document.clone()).unwrap();
        assert_eq!(e.redo.len(), count);
        let original = e.document.clone();
        let mut invalid = original.clone();
        invalid.objects[0].scale[0] = 0.;
        assert!(e.commit(invalid).is_err());
        assert_eq!(e.document, original);
        assert_eq!(e.redo.len(), count);
        e.redo();
        assert_eq!(e.document.objects[0].position[0], 6.);
    }
    #[test]
    fn large_document_history_retains_only_changed_objects() {
        let mut e = Editor::new();
        for id in 2..=10_000 {
            let mut o = e.document.objects[0].clone();
            o.id = id;
            e.document.objects.push(o);
        }
        for step in 1..=120 {
            let mut next = e.document.clone();
            next.objects[5000].position[0] = step as f32;
            e.commit(next).unwrap();
        }
        let retained: usize = e
            .undo
            .iter()
            .map(|entry| entry.before.len() + entry.after.len())
            .sum();
        assert_eq!(retained, 200);
        let delta_bytes: usize = e.undo.capacity() * std::mem::size_of::<HistoryEntry>()
            + e.undo
                .iter()
                .map(|entry| {
                    (entry.before.capacity() + entry.after.capacity())
                        * std::mem::size_of::<Object>()
                        + entry
                            .before
                            .iter()
                            .chain(&entry.after)
                            .map(|o| o.name.capacity() + o.kind.capacity())
                            .sum::<usize>()
                })
                .sum::<usize>();
        let old_object_bytes = 100 * 10_000 * std::mem::size_of::<Object>();
        assert!(delta_bytes * 100 < old_object_bytes);
        println!("History allocation estimate: delta={delta_bytes} bytes; previous object storage alone={old_object_bytes} bytes");
        for _ in 0..100 {
            e.undo();
        }
        assert_eq!(e.document.objects[5000].position[0], 0.);
        for _ in 0..100 {
            e.redo();
        }
        assert_eq!(e.document.objects[5000].position[0], 100.);
    }
    #[test]
    fn history_roundtrip() {
        let mut e = Editor::new();
        let initial = e.document.clone();
        let mut d = initial.clone();
        d.objects[0].position[0] = 3.;
        e.commit(d.clone()).unwrap();
        e.undo();
        assert_eq!(e.document, initial);
        e.redo();
        assert_eq!(e.document, d);
    }
    #[test]
    fn reject_invalid_import() {
        let mut d = Document::default();
        d.objects[0].scale[0] = 0.;
        assert!(d.validate().is_err());
        d.objects[0].scale[0] = 1.;
        d.objects.push(d.objects[0].clone());
        assert!(d.validate().is_err());
    }
    #[test]
    fn edit_after_undo_discards_redo() {
        let mut e = Editor::new();
        let mut d = e.document.clone();
        d.objects[0].mirror = true;
        e.commit(d).unwrap();
        e.undo();
        let mut d = e.document.clone();
        d.objects[0].name = "Renamed".into();
        e.commit(d).unwrap();
        assert!(e.redo.is_empty());
    }
}
