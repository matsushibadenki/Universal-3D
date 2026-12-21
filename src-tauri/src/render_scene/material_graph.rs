//! Host-owned material nodes evaluated by UNGE at render snapshot creation.
use super::Material;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
};
use unge_core::{Cardinality, Command, DataType, Document, Edge, Editor, Endpoint, Id, Port, Rect};
use unge_executor::{
    Cancellation, Definition, ExecutionContext, Inputs, LocalizedText, NodeExecutor, Outputs,
    PropertyDefinition, PropertySchema, PropertyType, Registry, Scheduler, Value,
};

type MaterialId = u32;
type NodeId = u32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialGraph {
    pub nodes: BTreeMap<NodeId, MaterialNode>,
    pub output: NodeId,
    // Key 0 identifies the output node, whose UNGE ID is nil.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub positions: BTreeMap<NodeId, [f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaterialNode {
    Source { material: MaterialId },
    Mix { a: NodeId, b: NodeId, factor: f32 },
}

const INVALID_GRAPH: &str = "Invalid material graph / マテリアルグラフが不正です / 材质节点图无效";
const OUTPUT: Id = Id::nil();
const SOURCE_TYPE: &str = "universal3d.material.source";
const MIX_TYPE: &str = "universal3d.material.mix";
const OUTPUT_TYPE: &str = "universal3d.material.output";

impl MaterialGraph {
    pub(super) fn same_evaluation(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.output == other.output
    }

    fn placement(&self, id: NodeId) -> Rect {
        let [x, y] = self.positions.get(&id).copied().unwrap_or_default();
        Rect {
            x,
            y,
            ..Rect::default()
        }
    }

    fn document(&self, materials: &BTreeMap<MaterialId, Material>) -> Result<Document, String> {
        if !(1..=64).contains(&self.nodes.len()) || self.nodes.contains_key(&0) {
            return Err(INVALID_GRAPH.into());
        }
        if self.positions.iter().any(|(&id, position)| {
            (id != 0 && !self.nodes.contains_key(&id))
                || position
                    .iter()
                    .any(|coordinate| !(0. ..=16_384.).contains(coordinate))
        }) {
            return Err(INVALID_GRAPH.into());
        }
        let registry = registry()?;
        let mut commands = Vec::new();
        let mut edges = Vec::new();
        for (&id, node) in &self.nodes {
            let (node_type, property) = match *node {
                MaterialNode::Source { material } => {
                    let material = materials.get(&material).ok_or(INVALID_GRAPH)?;
                    (
                        SOURCE_TYPE,
                        (
                            "material",
                            serde_json::to_value(material).map_err(|e| e.to_string())?,
                        ),
                    )
                }
                MaterialNode::Mix { a, b, factor } => {
                    if !(0. ..=1.).contains(&factor) {
                        return Err(INVALID_GRAPH.into());
                    }
                    edges.extend([
                        (a, Id::from_u128(id.into()), "a"),
                        (b, Id::from_u128(id.into()), "b"),
                    ]);
                    (MIX_TYPE, ("factor", serde_json::json!(factor)))
                }
            };
            let mut node = registry
                .definition(node_type)
                .ok_or(INVALID_GRAPH)?
                .instantiate();
            node.id = Id::from_u128(id.into());
            node.properties.insert(property.0.into(), property.1);
            commands.push(Command::AddNode {
                node,
                rect: self.placement(id),
            });
        }
        let mut node = registry
            .definition(OUTPUT_TYPE)
            .ok_or(INVALID_GRAPH)?
            .instantiate();
        node.id = OUTPUT;
        commands.push(Command::AddNode {
            node,
            rect: self.placement(0),
        });
        edges.push((self.output, OUTPUT, "input"));
        for (from, to, port) in edges {
            if !self.nodes.contains_key(&from) {
                return Err(INVALID_GRAPH.into());
            }
            commands.push(Command::Connect {
                edge: Edge {
                    id: Id::new_v4(),
                    from: Endpoint {
                        node: Id::from_u128(from.into()),
                        port: "material".into(),
                    },
                    to: Endpoint {
                        node: to,
                        port: port.into(),
                    },
                },
            });
        }
        let mut editor = Editor::new(Document::default(), 1).map_err(|e| e.to_string())?;
        editor
            .execute(Command::Batch { commands })
            .map_err(|e| format!("{INVALID_GRAPH} ({e})"))?;
        Ok(editor.document().clone())
    }

    pub(super) fn validate(
        &self,
        materials: &BTreeMap<MaterialId, Material>,
    ) -> Result<(), String> {
        let document = self.document(materials)?;
        registry()?.validate(document.graph())
    }

    pub(super) fn evaluate(
        &self,
        materials: &BTreeMap<MaterialId, Material>,
    ) -> Result<Material, String> {
        let document = self.document(materials)?;
        let report = pollster::block_on(Scheduler::new(1, 0).run(
            document.graph(),
            registry()?,
            Cancellation::default(),
        ))?;
        match report
            .nodes
            .get(&OUTPUT)
            .and_then(|node| node.outputs.get("material"))
        {
            Some(Value::Json(value)) => {
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())
            }
            _ => Err(INVALID_GRAPH.into()),
        }
    }
}

enum Executor {
    Source,
    Mix,
    Output,
}

impl NodeExecutor for Executor {
    fn execute(
        &self,
        context: ExecutionContext,
        mut inputs: Inputs,
    ) -> Pin<Box<dyn Future<Output = Result<Outputs, String>> + Send + '_>> {
        Box::pin(async move {
            let mut input =
                |name: &str| match inputs.remove(name).and_then(|mut values| values.pop()) {
                    Some(Value::Json(value)) => Ok(value),
                    _ => Err(INVALID_GRAPH),
                };
            let output = match self {
                Self::Source => context
                    .properties
                    .get("material")
                    .cloned()
                    .ok_or(INVALID_GRAPH)?,
                Self::Output => input("input")?,
                Self::Mix => {
                    let a = serde_json::from_value(input("a")?).map_err(|e| e.to_string())?;
                    let b = serde_json::from_value(input("b")?).map_err(|e| e.to_string())?;
                    let factor = context
                        .properties
                        .get("factor")
                        .and_then(|v| v.as_f64())
                        .ok_or(INVALID_GRAPH)? as f32;
                    serde_json::to_value(mix(&a, &b, factor)).map_err(|e| e.to_string())?
                }
            };
            Ok(BTreeMap::from([("material".into(), Value::Json(output))]))
        })
    }
}

fn mix(a: &Material, b: &Material, factor: f32) -> Material {
    let scalar = |a: f32, b: f32| (1. - factor) * a + factor * b;
    let rgb = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| scalar(a[i], b[i]));
    Material {
        base_color: rgb(a.base_color, b.base_color),
        roughness: scalar(a.roughness, b.roughness),
        metallic: scalar(a.metallic, b.metallic),
        sss_strength: scalar(a.sss_strength, b.sss_strength),
        sss_color: rgb(a.sss_color, b.sss_color),
        sss_radius: scalar(a.sss_radius, b.sss_radius),
        clear_coat: scalar(a.clear_coat, b.clear_coat),
        coat_roughness: scalar(a.coat_roughness, b.coat_roughness),
        layer_weight: scalar(a.layer_weight, b.layer_weight),
        layer_color: rgb(a.layer_color, b.layer_color),
        layer_roughness: scalar(a.layer_roughness, b.layer_roughness),
        transmission: scalar(a.transmission, b.transmission),
        frost: scalar(a.frost, b.frost),
        ior: scalar(a.ior, b.ior),
    }
}

fn registry() -> Result<&'static Registry, String> {
    static REGISTRY: OnceLock<Result<Registry, String>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            let mut registry = Registry::default();
            for (type_id, name, description, input_names, executor) in [
                (
                    SOURCE_TYPE,
                    ("Material", "材質", "材质"),
                    (
                        "Read material parameters",
                        "材質の設定を読み込む",
                        "读取材质参数",
                    ),
                    &[][..],
                    Executor::Source,
                ),
                (
                    MIX_TYPE,
                    ("Mix", "ミックス", "混合"),
                    (
                        "Interpolate two materials",
                        "2つの材質を補間する",
                        "插值混合两种材质",
                    ),
                    &["a", "b"][..],
                    Executor::Mix,
                ),
                (
                    OUTPUT_TYPE,
                    ("Output", "出力", "输出"),
                    (
                        "Send the result to the renderer",
                        "合成結果をレンダラーに渡す",
                        "将结果传给渲染器",
                    ),
                    &["input"][..],
                    Executor::Output,
                ),
            ] {
                let text = |(en, ja, zh_cn): (&str, &str, &str)| LocalizedText {
                    en: en.into(),
                    ja: ja.into(),
                    zh_cn: zh_cn.into(),
                };
                let port = |name: &str| Port {
                    name: name.into(),
                    data_type: DataType::Json,
                    cardinality: Cardinality::Single,
                    required: true,
                };
                let fields = match executor {
                    Executor::Source => BTreeMap::from([(
                        "material".into(),
                        PropertyDefinition {
                            name: text(name),
                            description: text(description),
                            value_type: PropertyType::Json,
                            required: true,
                            default: None,
                        },
                    )]),
                    Executor::Mix => BTreeMap::from([(
                        "factor".into(),
                        PropertyDefinition {
                            name: text(("Factor", "混合率", "混合比例")),
                            description: text(("Weight of input B", "入力Bの割合", "输入B的权重")),
                            value_type: PropertyType::Float {
                                minimum: Some(0.),
                                maximum: Some(1.),
                            },
                            required: true,
                            default: Some(serde_json::json!(0.5)),
                        },
                    )]),
                    Executor::Output => BTreeMap::new(),
                };
                let property_schema = PropertySchema {
                    fields,
                    additional_properties: false,
                };
                registry.register(
                    Definition {
                        type_id: type_id.into(),
                        version: "1".into(),
                        name: text(name),
                        description: text(description),
                        inputs: input_names.iter().map(|name| port(name)).collect(),
                        outputs: vec![port("material")],
                        pure: true,
                        property_schema,
                    },
                    Arc::new(executor),
                )?;
            }
            Ok(registry)
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_mix_evaluates_typed_output_and_rejects_cycle() {
        let a: Material = serde_json::from_value(serde_json::json!({
            "base_color": [0.0, 0.5, 1.0], "metallic": 0.0, "roughness": 0.25
        }))
        .unwrap();
        let b = Material {
            base_color: [1., 0.5, 0.],
            sss_strength: 1.,
            ..a.clone()
        };
        let materials = BTreeMap::from([(1, a), (2, b)]);
        let mut graph = MaterialGraph {
            output: 3,
            positions: BTreeMap::from([(0, [340., 80.]), (3, [190., 40.])]),
            nodes: BTreeMap::from([
                (1, MaterialNode::Source { material: 1 }),
                (2, MaterialNode::Source { material: 2 }),
                (
                    3,
                    MaterialNode::Mix {
                        a: 1,
                        b: 2,
                        factor: 0.25,
                    },
                ),
            ]),
        };
        let saved = serde_json::to_string(&graph).unwrap();
        let restored: MaterialGraph = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, graph);
        let document = restored.document(&materials).unwrap();
        assert_eq!(document.placement()[&OUTPUT].x, 340.);
        assert_eq!(document.placement()[&Id::from_u128(3)].y, 40.);
        let result = restored.evaluate(&materials).unwrap();
        assert_eq!(result.base_color, [0.25, 0.5, 0.75]);
        assert_eq!(result.sss_strength, 0.25);
        graph.nodes.insert(
            3,
            MaterialNode::Mix {
                a: 3,
                b: 2,
                factor: 0.25,
            },
        );
        assert!(graph.validate(&materials).is_err());
    }
}
