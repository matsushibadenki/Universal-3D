//! Transient visual feedback. Committed geometry and hit testing never move.
use crate::{Scene, SceneIndex};
use std::{collections::BTreeSet, time::Instant};
use unge_core::Id;

#[derive(Default)]
pub struct CanvasMotion {
    previous: Option<(BTreeSet<Id>, BTreeSet<Id>, BTreeSet<Id>)>,
    nodes: Vec<(Id, Instant)>,
    edges: Vec<(Id, Instant)>,
    reduced: bool,
    previous_collapsed: Option<BTreeSet<Id>>,
    last_scene: Option<Scene>,
    fold: Option<(Scene, Instant)>,
}
impl CanvasMotion {
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.nodes.clear();
            self.edges.clear();
            self.fold = None;
        }
    }
    pub fn active(&self) -> bool {
        !self.nodes.is_empty() || !self.edges.is_empty() || self.fold.is_some()
    }
    pub fn update(
        &mut self,
        index: &SceneIndex,
        selected: &BTreeSet<Id>,
        collapsed: &BTreeSet<Id>,
        scene: &mut Scene,
        zoom: f32,
    ) {
        let now = Instant::now();
        if self
            .previous_collapsed
            .as_ref()
            .is_some_and(|old| old != collapsed)
            && !self.reduced
        {
            self.fold = self.last_scene.take().map(|scene| (scene, now));
        }
        self.previous_collapsed = Some(collapsed.clone());
        let nodes = index.node_ids();
        let edges = index.edge_ids();
        if !self.reduced
            && let Some((old_nodes, old_edges, old_selection)) = &self.previous
        {
            for id in nodes
                .difference(old_nodes)
                .chain(selected.difference(old_selection))
            {
                if !self.nodes.iter().any(|(existing, _)| existing == id) {
                    self.nodes.push((*id, now));
                }
            }
            self.edges
                .extend(edges.difference(old_edges).map(|id| (*id, now)));
        }
        self.previous = Some((nodes, edges, selected.clone()));
        if let Some((outgoing, start)) = &self.fold {
            let t = now.duration_since(*start).as_secs_f32() / 0.28;
            if t < 1. {
                blend_fold(outgoing, scene, t * t * (3. - 2. * t));
            } else {
                self.fold = None;
            }
        }
        self.last_scene = Some(scene.clone());
        self.nodes.retain(|(id, start)| {
            let progress = now.duration_since(*start).as_secs_f32() / 0.36;
            if progress >= 1. {
                return false;
            }
            index.node_pulse(*id, collapsed, scene, progress, zoom)
        });
        self.edges.retain(|(id, start)| {
            let progress = now.duration_since(*start).as_secs_f32() / 0.5;
            if progress >= 1. {
                return false;
            }
            index.edge_pulse(*id, collapsed, scene, progress, zoom)
        });
    }
}

// Retain draw order and label clipping while dissolving changed geometry.
// Identical geometry keeps full opacity so unrelated nodes do not flash.
fn blend_fold(outgoing: &Scene, incoming: &mut Scene, t: f32) {
    let key = |quad: &crate::Quad| -> Vec<u8> { bytemuck::bytes_of(quad).to_vec() };
    let old_keys: BTreeSet<_> = outgoing.quads.iter().map(key).collect();
    let new_keys: BTreeSet<_> = incoming.quads.iter().map(key).collect();
    let same_label = |a: &crate::TextLabel, b: &crate::TextLabel| {
        a.text == b.text && a.rect == b.rect && a.color == b.color && a.font_size == b.font_size
    };
    let mut quads = outgoing.quads.clone();
    for quad in &mut quads {
        if quad.params[2] > 0.5 {
            continue;
        }
        quad.color[3] *= if new_keys.contains(&key(quad)) {
            0.
        } else {
            1. - t
        };
    }
    let offset = quads.len();
    let mut labels = outgoing.labels.clone();
    for label in &mut labels {
        label.color[3] *= if incoming.labels.iter().any(|other| same_label(label, other)) {
            0.
        } else {
            1. - t
        };
    }
    for quad in &mut incoming.quads {
        if quad.params[2] > 0.5 {
            quad.color[3] = 0.;
            continue;
        }
        if !old_keys.contains(&key(quad)) {
            quad.color[3] *= t;
        }
    }
    for label in &mut incoming.labels {
        if !outgoing.labels.iter().any(|other| same_label(label, other)) {
            label.color[3] *= t;
        }
        label.after_quad += offset;
    }
    quads.append(&mut incoming.quads);
    labels.append(&mut incoming.labels);
    incoming.quads = quads;
    incoming.labels = labels;
}

#[cfg(test)]
mod tests {
    use super::*;
    use unge_core::*;
    #[test]
    fn fold_blends_geometry_and_preserves_label_draw_order() {
        let mut outgoing = Scene::default();
        outgoing.quads.push(crate::Quad {
            rect: [0., 0., 20., 20.],
            color: [1.; 4],
            params: [0.; 4],
        });
        let mut incoming = Scene::default();
        incoming.quads.push(crate::Quad {
            rect: [0., 0., 5., 5.],
            color: [1.; 4],
            params: [0.; 4],
        });
        incoming.labels.push(crate::TextLabel {
            text: "Group".into(),
            rect: unge_core::Rect::default(),
            font_size: 12.,
            right_aligned: false,
            color: [1.; 4],
            after_quad: 1,
        });
        blend_fold(&outgoing, &mut incoming, 0.25);
        assert_eq!(incoming.quads.len(), 2);
        assert_eq!(incoming.quads[0].color[3], 0.75);
        assert_eq!(incoming.quads[1].color[3], 0.25);
        assert_eq!(incoming.labels[0].after_quad, 2);
        assert_eq!(incoming.labels[0].color[3], 0.25);
        let mut motion = CanvasMotion {
            fold: Some((outgoing, Instant::now())),
            ..Default::default()
        };
        assert!(motion.active());
        motion.set_reduced(true);
        assert!(!motion.active());
    }

    #[test]
    fn feedback_is_transient_and_does_not_change_document_geometry() {
        let mut editor = Editor::new(Document::default(), 256).unwrap();
        let mut motion = CanvasMotion::default();
        let selected = BTreeSet::new();
        let collapsed = BTreeSet::new();
        let mut scene = Scene::default();
        motion.update(
            &SceneIndex::new(editor.document()),
            &selected,
            &collapsed,
            &mut scene,
            1.,
        );
        assert!(!motion.active());
        let id = Id::from_u128(1);
        editor
            .execute(Command::AddNode {
                node: Node {
                    id,
                    type_id: "test".into(),
                    inputs: vec![],
                    outputs: vec![],
                    properties: Properties::default(),
                },
                rect: Rect::default(),
            })
            .unwrap();
        let index = SceneIndex::new(editor.document());
        motion.update(&index, &selected, &collapsed, &mut scene, 1.);
        assert!(motion.active());
        assert_eq!(scene.quads.len(), 4);
        motion.nodes[0].1 = Instant::now() - std::time::Duration::from_secs(1);
        scene.quads.clear();
        motion.update(&index, &selected, &collapsed, &mut scene, 1.);
        assert!(!motion.active());
        assert!(scene.quads.is_empty());
        motion.update(
            &index,
            &[id].into_iter().collect(),
            &collapsed,
            &mut scene,
            1.,
        );
        assert!(motion.active());
        assert_eq!(editor.document().placement()[&id], Rect::default());
    }
}
