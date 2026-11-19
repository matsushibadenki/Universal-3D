//! An object's source feeds each modifier in order, then the evaluated output.
//! References are local to the stack, so reordering cannot introduce cycles.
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
}

#[derive(Clone, Copy)]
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
        self.stages
            .iter()
            .filter(|stage| stage.enabled)
            .fold(self.source, |mut input, stage| {
                match stage.channel {
                    Channel::Mirror => input.mirror = stage.value,
                    Channel::Visibility => input.visible = stage.value,
                }
                input
            })
    }
}
