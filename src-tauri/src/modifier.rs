//! An object's source feeds each modifier in order, then the evaluated output.
//! Cross-object visibility references are evaluated in topological order.
use serde::{Deserialize, Serialize};

pub const MAX_MODIFIERS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Mirror,
    Visibility,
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

/// Evaluate only after all sources are ready. A queue avoids recursion on long chains.
pub fn resolve<'a>(
    objects: impl Iterator<Item = &'a crate::document::Object>,
) -> Result<std::collections::HashMap<u64, Output>, String> {
    use std::collections::{HashMap, VecDeque};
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
        let output = Graph {
            source: Output {
                mirror: object.mirror,
                visible: object.visible,
            },
            stages: &object.modifiers,
        }
        .evaluate_with(|source| outputs.get(&source).copied());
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
