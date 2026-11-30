//! An object's source feeds each modifier in order, then the evaluated output.
//! Cross-object visibility references are evaluated in topological order.
use crate::document::Object;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

pub const MAX_MODIFIERS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Mirror,
    Visibility,
    Subdivision,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    pub channel: Channel,
    pub value: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Output {
    pub mirror: bool,
    pub visible: bool,
}

/// A linear dependency graph. Each stage consumes the previous stage's output.
/// Consumers share the immutable source mesh and the existing object change IDs.
pub struct Graph<'a> {
    pub source: Output,
    pub stages: &'a [Modifier],
}

impl Graph<'_> {
    pub fn evaluate(&self) -> Output {
        self.evaluate_with(|_| None)
    }

    fn evaluate_with(&self, lookup: impl Fn(u64) -> Option<Output>) -> Output {
        self.stages
            .iter()
            .filter(|stage| stage.enabled)
            .fold(self.source, |mut input, stage| {
                match stage.channel {
                    Channel::Subdivision => {}
                    Channel::Mirror => input.mirror = stage.value,
                    Channel::Visibility => {
                        input.visible = stage
                            .source_id
                            .and_then(&lookup)
                            .map_or(stage.value, |source| source.visible);
                    }
                }
                input
            })
    }
}

pub fn sources(object: &Object) -> impl Iterator<Item = u64> + '_ {
    object.modifiers.iter().filter_map(|stage| stage.source_id)
}

#[derive(Default)]
pub struct Dependents(HashMap<u64, HashSet<u64>>);

impl Dependents {
    pub fn insert(&mut self, object: &Object) {
        for source in sources(object) {
            self.0.entry(source).or_default().insert(object.id);
        }
    }

    pub fn remove(&mut self, object: &Object) {
        for source in sources(object) {
            if let Some(targets) = self.0.get_mut(&source) {
                targets.remove(&object.id);
                if targets.is_empty() {
                    self.0.remove(&source);
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn refresh(
        &self,
        objects: &mut [Object],
        indices: &HashMap<u64, usize>,
        roots: impl Iterator<Item = u64>,
    ) -> Vec<u64> {
        let mut affected = HashSet::new();
        let mut pending: Vec<_> = roots
            .filter(|id| self.0.contains_key(id) || sources(&objects[indices[id]]).next().is_some())
            .filter(|id| affected.insert(*id))
            .collect();
        if pending.is_empty() {
            return Vec::new();
        }
        while let Some(id) = pending.pop() {
            for &target in self.0.get(&id).into_iter().flatten() {
                if affected.insert(target) {
                    pending.push(target);
                }
            }
        }

        let mut ready = VecDeque::new();
        let mut incoming: HashMap<_, _> = affected
            .iter()
            .map(|&id| {
                // The reverse index deduplicates multiple stages using the same source.
                let unique: HashSet<_> = sources(&objects[indices[&id]])
                    .filter(|source| affected.contains(source))
                    .collect();
                if unique.is_empty() {
                    ready.push_back(id);
                }
                (id, unique.len())
            })
            .collect();

        let mut changed = Vec::new();
        while let Some(id) = ready.pop_front() {
            let index = indices[&id];
            let object = &objects[index];
            let next = sources(object).next().map(|_| {
                object_graph(object)
                    .evaluate_with(|source| {
                        let source = &objects[indices[&source]];
                        Some(Output {
                            visible: source.evaluated_visibility(),
                            mirror: false,
                        })
                    })
                    .visible
            });
            if object.resolved_visibility != next {
                objects[index].resolved_visibility = next;
                changed.push(id);
            }
            for target in self.0.get(&id).into_iter().flatten() {
                let count = incoming.get_mut(target).expect("affected dependent");
                *count -= 1;
                if *count == 0 {
                    ready.push_back(*target);
                }
            }
        }
        changed
    }
}

fn object_graph(object: &Object) -> Graph<'_> {
    Graph {
        source: Output {
            mirror: object.mirror,
            visible: object.visible,
        },
        stages: &object.modifiers,
    }
}

/// Evaluate only after all sources are ready. A queue avoids recursion on long chains.
pub fn resolve<'a>(
    objects: impl Iterator<Item = &'a crate::document::Object>,
) -> Result<std::collections::HashMap<u64, Output>, String> {
    let objects: HashMap<_, _> = objects.map(|object| (object.id, object)).collect();
    let mut incoming = HashMap::new();
    let mut dependents: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut ready = VecDeque::new();
    for (&id, object) in &objects {
        let mut count = 0;
        for source in object.modifiers.iter().filter_map(|stage| stage.source_id) {
            if !objects.contains_key(&source) {
                return Err("Modifier source is missing or still in use / Modifierの参照先がないか使用中です / 修改器引用不存在或仍在使用".into());
            }
            dependents.entry(source).or_default().push(id);
            count += 1;
        }
        incoming.insert(id, count);
        if count == 0 {
            ready.push_back(id);
        }
    }
    let mut outputs = HashMap::with_capacity(objects.len());
    while let Some(id) = ready.pop_front() {
        let object = objects[&id];
        let output = object_graph(object).evaluate_with(|source| outputs.get(&source).copied());
        outputs.insert(id, output);
        for target in dependents.get(&id).into_iter().flatten() {
            let count = incoming.get_mut(target).unwrap();
            *count -= 1;
            if *count == 0 {
                ready.push_back(*target);
            }
        }
    }
    if outputs.len() != objects.len() {
        return Err(
            "Modifier dependency cycle / Modifierの参照が循環しています / 修改器存在循环依赖"
                .into(),
        );
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_refresh_matches_full_resolution_and_skips_disconnected_links() {
        let base = crate::document::Document::default().objects.remove(0);
        let mut objects: Vec<_> = (1..=6).map(|id| Object { id, ..base.clone() }).collect();
        for (target, source) in [(2, 1), (3, 1), (3, 2), (3, 2), (6, 5)] {
            objects[target - 1].modifiers.push(Modifier {
                channel: Channel::Visibility,
                source_id: Some(source as u64),
                value: false,
                enabled: true,
            });
        }
        let mut index = Dependents::default();
        let indices = objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        for object in &objects {
            index.insert(object);
        }
        // A disconnected cache entry acts as a sentinel for unwanted evaluation.
        assert!(index
            .refresh(&mut objects, &indices, [4].into_iter())
            .is_empty());
        objects[0].visible = false;
        let mut changed = index.refresh(&mut objects, &indices, [1].into_iter());
        changed.sort_unstable();
        assert_eq!(changed, vec![2, 3]);
        assert_eq!(objects[5].resolved_visibility, None);
        let full = resolve(objects.iter()).unwrap();
        for object in &objects[..3] {
            assert_eq!(object.evaluated_visibility(), full[&object.id].visible);
        }
    }
}
