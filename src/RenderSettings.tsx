import { useEffect, useReducer, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, Plus, Redo2, Trash2, Undo2 } from "lucide-react";
import { MaterialGraphEditor, type MaterialGraph } from "./MaterialGraphEditor";
import { dictionaries, type Language } from "./i18n";
import type { SceneObject } from "./types";

type Vec3 = [number, number, number];
type Material = {
  sss_strength: number;
  sss_radius: number;
  sss_color: Vec3;
  clear_coat: number;
  coat_roughness: number;
  layer_weight: number;
  layer_color: Vec3;
  layer_roughness: number;
  base_color: Vec3;
  roughness: number;
  metallic: number;
  transmission: number;
  frost: number;
  ior: number;
};
type Light = {
  position: Vec3;
  color: Vec3;
  power_watts: number;
  group?: number;
  area?: { width: number; height: number; normal: Vec3 };
};
type Camera = { position: Vec3; target: Vec3; vertical_fov_degrees: number };
type Configuration = {
  materials: Record<string, Material>;
  material_graphs?: Record<string, MaterialGraph>;
  lights: Record<string, Light>;
  cameras: Record<string, Camera>;
  assignments: Record<string, number>;
  environment?: {
    path: string;
    intensity: number;
    rotation_degrees: number;
    group?: number;
  };
  settings: {
    width: number;
    height: number;
    samples: number;
    adaptive_sampling?: boolean;
    caustics?: boolean;
    camera_id: number | null;
    meters_per_unit: number;
  };
};
type Bucket = "materials" | "lights" | "cameras";

type DraftHistory = {
  past: Configuration[];
  draft: Configuration | null;
  future: Configuration[];
};

type DraftAction =
  | { type: "reset"; configuration: Configuration | null }
  | { type: "update"; edit: (next: Configuration) => void }
  | { type: "undo" }
  | { type: "redo" };

function draftReducer(
  history: DraftHistory,
  action: DraftAction,
): DraftHistory {
  if (action.type === "reset") {
    return { past: [], draft: action.configuration, future: [] };
  }
  const { draft, past, future } = history;
  if (!draft) return history;
  switch (action.type) {
    case "update": {
      const next = structuredClone(draft);
      action.edit(next);
      return { past: [...past.slice(-31), draft], draft: next, future: [] };
    }
    case "undo": {
      const previous = past.at(-1);
      return previous
        ? {
            past: past.slice(0, -1),
            draft: previous,
            future: [draft, ...future],
          }
        : history;
    }
    case "redo": {
      const next = future[0];
      return next
        ? { past: [...past, draft], draft: next, future: future.slice(1) }
        : history;
    }
  }
}

const labels = {
  en: {
    environment: "HDR environment",
    chooseHdr: "Choose HDR image",
    intensity: "Intensity",
    rotation: "Rotation (°)",
    title: "Render settings",
    materials: "Materials",
    lights: "Lights",
    lightType: "Light type",
    lightGroup: "Light group",
    pointLight: "Point",
    areaLight: "Rectangle",
    emissionDirection: "Emission direction",
    cameras: "Cameras",
    output: "Output",
    width: "Width",
    height: "Height",
    samples: "Samples",
    adaptiveSampling: "Adaptive sampling",
    caustics: "Glass caustics",
    units: "Meters per unit",
    active: "Render camera",
    none: "None",
    color: "Linear RGB",
    position: "Position",
    target: "Target",
    fov: "Vertical FOV (°)",
    power: "Power (W)",
    roughness: "Roughness",
    sss_strength: "SSS Strength",
    sss_radius: "SSS Radius",
    sss_color: "SSS Color",
    clear_coat: "Clear coat",
    coat_roughness: "Coat roughness",
    layer_weight: "Layer weight",
    layer_color: "Layer color",
    layer_roughness: "Layer roughness",
    transmission: "Transmission",
    frost: "Frost",
    ior: "IOR",
    metallic: "Metallic",
    assignment: "Material assignment",
    add: "Add",
    remove: "Remove",
    materialInUse: "Used by a material graph",
    apply: "Apply",
    close: "Close",
    reload: "Reload",
    loading: "Loading…",
  },
  ja: {
    environment: "HDR環境",
    chooseHdr: "HDR画像を選択",
    intensity: "強度",
    rotation: "回転 (°)",
    title: "レンダー設定",
    materials: "材質",
    lights: "光源",
    lightType: "光源の種類",
    lightGroup: "ライトグループ",
    pointLight: "点光源",
    areaLight: "矩形",
    emissionDirection: "発光方向",
    cameras: "カメラ",
    output: "出力",
    width: "幅",
    height: "高さ",
    samples: "サンプル数",
    adaptiveSampling: "適応サンプリング",
    caustics: "ガラスのコースティクス",
    units: "1単位あたりのメートル",
    active: "レンダーカメラ",
    none: "なし",
    color: "線形RGB",
    position: "位置",
    target: "注視点",
    fov: "垂直画角 (°)",
    power: "出力 (W)",
    roughness: "粗さ",
    sss_strength: "SSSの強度",
    sss_radius: "SSSの半径",
    sss_color: "SSSの色",
    clear_coat: "クリアコート",
    coat_roughness: "コートの粗さ",
    layer_weight: "中間層の強度",
    layer_color: "中間層の色",
    layer_roughness: "中間層の粗さ",
    transmission: "透過率",
    frost: "曇り度",
    ior: "屈折率",
    metallic: "金属度",
    assignment: "材質の割り当て",
    add: "追加",
    remove: "削除",
    materialInUse: "マテリアルグラフで使用中",
    apply: "適用",
    close: "閉じる",
    reload: "再読み込み",
    loading: "読み込み中…",
  },
  zh: {
    environment: "HDR 环境",
    chooseHdr: "选择 HDR 图像",
    intensity: "强度",
    rotation: "旋转 (°)",
    title: "渲染设置",
    materials: "材质",
    lights: "光源",
    lightType: "光源类型",
    lightGroup: "灯光组",
    pointLight: "点光源",
    areaLight: "矩形",
    emissionDirection: "发光方向",
    cameras: "相机",
    output: "输出",
    width: "宽度",
    height: "高度",
    samples: "采样数",
    adaptiveSampling: "自适应采样",
    caustics: "玻璃焦散",
    units: "每单位米数",
    active: "渲染相机",
    none: "无",
    color: "线性 RGB",
    position: "位置",
    target: "目标点",
    fov: "垂直视场角 (°)",
    power: "功率 (W)",
    roughness: "粗糙度",
    sss_strength: "次表面散射强度",
    sss_radius: "次表面散射半径",
    sss_color: "次表面散射颜色",
    clear_coat: "清漆强度",
    coat_roughness: "清漆粗糙度",
    layer_weight: "中间层强度",
    layer_color: "中间层颜色",
    layer_roughness: "中间层粗糙度",
    transmission: "透射率",
    frost: "磨砂度",
    ior: "折射率",
    metallic: "金属度",
    assignment: "材质分配",
    add: "添加",
    remove: "删除",
    materialInUse: "材质节点图正在使用",
    apply: "应用",
    close: "关闭",
    reload: "重新加载",
    loading: "正在加载…",
  },
} as const;

const defaults: { [K in Bucket]: Configuration[K][string] } = {
  materials: {
    sss_strength: 0,
    sss_radius: 0.2,
    sss_color: [1, 1, 1],
    clear_coat: 0,
    coat_roughness: 0.2,
    layer_weight: 0,
    layer_color: [0.8, 0.45, 0.18],
    layer_roughness: 0.4,
    base_color: [0.8, 0.8, 0.8],
    roughness: 0.5,
    metallic: 0,
    transmission: 0,
    frost: 0,
    ior: 1.5,
  },
  lights: { position: [0, 2, 3], color: [1, 1, 1], power_watts: 100 },
  cameras: { position: [0, 0, 4], target: [0, 0, 0], vertical_fov_degrees: 45 },
};

function GroupSelect({
  label,
  value,
  change,
}: {
  label: string;
  value: number;
  change: (id: number) => void;
}) {
  return (
    <label>
      {label}
      <select
        value={value}
        onChange={(event) => change(Number(event.currentTarget.value))}
      >
        {[0, 1, 2, 3].map((id) => (
          <option key={id} value={id}>
            G{id + 1}
          </option>
        ))}
      </select>
    </label>
  );
}

function Numeric({
  name,
  value,
  change,
  step = "any",
}: {
  name: string;
  value: number;
  change: (value: number) => void;
  step?: number | "any";
}) {
  return (
    <label>
      {name}
      <input
        type="number"
        step={step}
        required
        value={Number.isFinite(value) ? value : ""}
        onChange={(event) => change(event.currentTarget.valueAsNumber)}
      />
    </label>
  );
}

function Vector({
  name,
  axes,
  value,
  change,
}: {
  name: string;
  axes: string[];
  value: Vec3;
  change: (value: Vec3) => void;
}) {
  return (
    <fieldset>
      <legend>{name}</legend>
      <div className="render-fields">
        {axes.map((axis, index) => (
          <Numeric
            key={axis}
            name={axis}
            value={value[index]}
            change={(number) => {
              const copy: Vec3 = [...value];
              copy[index] = number;
              change(copy);
            }}
          />
        ))}
      </div>
    </fieldset>
  );
}

export function RenderSettings({
  language,
  objects,
  close,
}: {
  language: Language;
  objects: SceneObject[];
  close: () => void;
}) {
  const t = labels[language];
  const [{ draft, past, future }, dispatchDraft] = useReducer(draftReducer, {
    past: [],
    draft: null,
    future: [],
  });
  const [base, setBase] = useState(0);
  const [error, setError] = useState("");
  const [choosingHdr, setChoosingHdr] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reload, setReload] = useState(0);
  const [objectId, setObjectId] = useState("");
  const [tab, setTab] = useState<Bucket | "output">("output");
  useEffect(() => {
    let active = true;
    invoke<{ revision: number; configuration: Configuration }>(
      "get_render_scene_info",
    )
      .then((info) => {
        if (!active) return;
        setBase(info.revision);
        dispatchDraft({ type: "reset", configuration: info.configuration });
      })
      .catch((failure) => {
        if (active) setError(String(failure));
      });
    return () => {
      active = false;
    };
  }, [reload]);

  const update = (edit: (next: Configuration) => void) =>
    dispatchDraft({ type: "update", edit });
  function add(bucket: Bucket) {
    update((next) => {
      let id = 1;
      while (Object.hasOwn(next[bucket], id)) id++;
      Object.assign(next[bucket], { [id]: structuredClone(defaults[bucket]) });
      if (bucket === "cameras" && next.settings.camera_id === null)
        next.settings.camera_id = id;
    });
  }
  function remove(bucket: Bucket, id: string) {
    update((next) => {
      delete next[bucket][id];
      if (bucket === "cameras" && next.settings.camera_id === Number(id))
        next.settings.camera_id = null;
      if (bucket === "materials") {
        if (next.material_graphs) delete next.material_graphs[id];
        for (const object of Object.keys(next.assignments)) {
          if (next.assignments[object] === Number(id))
            delete next.assignments[object];
        }
      }
    });
  }
  async function chooseHdr() {
    setChoosingHdr(true);
    setError("");
    try {
      const path = await invoke<string | null>("choose_hdr_environment");
      if (path)
        update((next) => {
          next.environment = {
            path,
            intensity: next.environment?.intensity ?? 1,
            rotation_degrees: next.environment?.rotation_degrees ?? 0,
            group: next.environment?.group ?? 0,
          };
        });
    } catch (failure) {
      setError(String(failure));
    } finally {
      setChoosingHdr(false);
    }
  }

  async function apply() {
    if (!draft || busy || choosingHdr) return;
    setBusy(true);
    setError("");
    try {
      await invoke("execute", {
        command: { type: "set_render_configuration", configuration: draft },
        baseRevision: base,
      });
      close();
    } catch (failure) {
      setError(String(failure));
      setBusy(false);
    }
  }
  const xyz = ["X", "Y", "Z"];
  const rgb = ["R", "G", "B"];
  const selectedObject = objects.find(
    (object) => String(object.id) === objectId,
  );
  const materialIds = Object.keys(draft?.materials ?? {}).map(Number);
  const usedByOtherGraph = (materialId: string) =>
    Object.entries(draft?.material_graphs ?? {}).some(
      ([target, graph]) =>
        target !== materialId &&
        Object.values(graph.nodes).some(
          (node) =>
            node.type === "source" && node.material === Number(materialId),
        ),
    );
  return (
    <section
      className="usd-dialog render-settings"
      aria-labelledby="render-settings-title"
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key === "Escape" && !event.defaultPrevented && !busy) {
          close();
          return;
        }
        if (
          event.defaultPrevented ||
          busy ||
          event.altKey ||
          !(event.metaKey || event.ctrlKey)
        )
          return;
        if (
          event.target instanceof HTMLInputElement ||
          event.target instanceof HTMLTextAreaElement
        )
          return;
        const key = event.key.toLowerCase();
        if (key !== "z" && key !== "y") return;
        event.preventDefault();
        dispatchDraft({
          type: key === "y" || event.shiftKey ? "redo" : "undo",
        });
      }}
    >
      <header>
        <strong id="render-settings-title">{t.title}</strong>
      </header>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void apply();
        }}
      >
        <fieldset disabled={busy} className="render-settings-body">
          <nav aria-label={t.title} className="render-tabs">
            {(["output", "materials", "lights", "cameras"] as const).map(
              (section) => (
                <button
                  type="button"
                  aria-pressed={tab === section}
                  key={section}
                  onClick={() => setTab(section)}
                >
                  {t[section]}
                </button>
              ),
            )}
          </nav>
          {!draft && !error && <p>{t.loading}</p>}
          {draft && tab === "output" && (
            <>
              <div className="render-fields">
                {(["width", "height", "samples", "units"] as const).map(
                  (name) => {
                    const field = name === "units" ? "meters_per_unit" : name;
                    return (
                      <Numeric
                        key={name}
                        name={t[name]}
                        value={draft.settings[field]}
                        step={name === "units" ? "any" : 1}
                        change={(value) =>
                          update((next) => {
                            next.settings[field] = value;
                          })
                        }
                      />
                    );
                  },
                )}
              </div>
              <label>
                <input
                  type="checkbox"
                  checked={draft.settings.adaptive_sampling ?? true}
                  onChange={(event) => {
                    const checked = event.currentTarget.checked;
                    update((next) => {
                      next.settings.adaptive_sampling = checked;
                    });
                  }}
                />
                {t.adaptiveSampling}
              </label>
              <label>
                <input
                  type="checkbox"
                  checked={draft.settings.caustics ?? false}
                  onChange={(event) => {
                    const checked = event.currentTarget.checked;
                    update((next) => {
                      next.settings.caustics = checked;
                    });
                  }}
                />
                {t.caustics}
              </label>
              <label>
                {t.active}
                <select
                  value={draft.settings.camera_id ?? ""}
                  onChange={(event) => {
                    const id = event.currentTarget.value;
                    update((next) => {
                      next.settings.camera_id = id ? Number(id) : null;
                    });
                  }}
                >
                  <option value="">{t.none}</option>
                  {Object.keys(draft.cameras).map((id) => (
                    <option key={id} value={id}>
                      #{id}
                    </option>
                  ))}
                </select>
              </label>
              <fieldset>
                <legend>{t.environment}</legend>
                <div className="render-fields">
                  <button
                    type="button"
                    className="render-icon-button"
                    title={t.chooseHdr}
                    aria-label={t.chooseHdr}
                    disabled={choosingHdr}
                    onClick={() => void chooseHdr()}
                  >
                    <FolderOpen size={16} />
                  </button>
                  {draft.environment && (
                    <>
                      <span
                        className="render-hdr-name"
                        title={draft.environment.path}
                      >
                        {draft.environment.path.split(/[\\/]/).at(-1)}
                      </span>
                      <button
                        type="button"
                        className="render-icon-button"
                        title={t.remove}
                        aria-label={t.remove}
                        disabled={choosingHdr}
                        onClick={() =>
                          update((next) => {
                            delete next.environment;
                          })
                        }
                      >
                        <Trash2 size={15} />
                      </button>
                    </>
                  )}
                </div>
                {draft.environment && (
                  <div className="render-fields">
                    <GroupSelect
                      label={t.lightGroup}
                      value={draft.environment.group ?? 0}
                      change={(group) =>
                        update((next) => {
                          if (next.environment) next.environment.group = group;
                        })
                      }
                    />
                    <Numeric
                      name={t.intensity}
                      value={draft.environment.intensity}
                      change={(value) =>
                        update((next) => {
                          if (next.environment)
                            next.environment.intensity = value;
                        })
                      }
                    />
                    <Numeric
                      name={t.rotation}
                      value={draft.environment.rotation_degrees}
                      change={(value) =>
                        update((next) => {
                          if (next.environment)
                            next.environment.rotation_degrees = value;
                        })
                      }
                    />
                  </div>
                )}
              </fieldset>
            </>
          )}
          {draft && tab !== "output" && (
            <>
              <button
                type="button"
                className="render-icon-button"
                title={t.add}
                aria-label={t.add}
                onClick={() => add(tab)}
              >
                <Plus size={16} />
              </button>
              {Object.keys(draft[tab]).map((id) => (
                <fieldset key={id}>
                  <legend>#{id}</legend>
                  {tab === "materials" && (
                    <>
                      <Vector
                        name={t.color}
                        axes={rgb}
                        value={draft.materials[id].base_color}
                        change={(value) =>
                          update((next) => {
                            next.materials[id].base_color = value;
                          })
                        }
                      />
                      <div className="render-fields">
                        {(
                          [
                            "roughness",
                            "metallic",
                            "transmission",
                            "ior",
                            "frost",
                            "layer_weight",
                            "layer_roughness",
                            "clear_coat",
                            "coat_roughness",
                            "sss_strength",
                            "sss_radius",
                          ] as const
                        ).map((field) => (
                          <Numeric
                            key={field}
                            name={t[field]}
                            value={draft.materials[id][field]}
                            change={(value) =>
                              update((next) => {
                                next.materials[id][field] = value;
                              })
                            }
                          />
                        ))}
                      </div>
                      <Vector
                        name={t.layer_color}
                        axes={rgb}
                        value={draft.materials[id].layer_color}
                        change={(value) =>
                          update((next) => {
                            next.materials[id].layer_color = value;
                          })
                        }
                      />
                      <Vector
                        name={t.sss_color}
                        axes={rgb}
                        value={draft.materials[id].sss_color}
                        change={(value) =>
                          update((next) => {
                            next.materials[id].sss_color = value;
                          })
                        }
                      />
                      <MaterialGraphEditor
                        graph={draft.material_graphs?.[id]}
                        material={Number(id)}
                        materialIds={materialIds}
                        language={language}
                        change={(graph) =>
                          update((next) => {
                            if (graph)
                              (next.material_graphs ??= {})[id] = graph;
                            else if (next.material_graphs)
                              delete next.material_graphs[id];
                          })
                        }
                      />
                    </>
                  )}
                  {tab === "lights" && (
                    <>
                      <GroupSelect
                        label={t.lightGroup}
                        value={draft.lights[id].group ?? 0}
                        change={(group) =>
                          update((next) => {
                            next.lights[id].group = group;
                          })
                        }
                      />
                      <label>
                        {t.lightType}
                        <select
                          value={draft.lights[id].area ? "area" : "point"}
                          onChange={(event) => {
                            const isArea = event.currentTarget.value === "area";
                            update((next) => {
                              if (isArea)
                                next.lights[id].area = {
                                  width: 2,
                                  height: 1,
                                  normal: [0, -1, 0],
                                };
                              else delete next.lights[id].area;
                            });
                          }}
                        >
                          <option value="point">{t.pointLight}</option>
                          <option value="area">{t.areaLight}</option>
                        </select>
                      </label>
                      {draft.lights[id].area && (
                        <>
                          <div className="render-fields">
                            {(["width", "height"] as const).map((field) => (
                              <Numeric
                                key={field}
                                name={t[field]}
                                value={draft.lights[id].area![field]}
                                change={(value) =>
                                  update((next) => {
                                    const area = next.lights[id].area;
                                    if (area) area[field] = value;
                                  })
                                }
                              />
                            ))}
                          </div>
                          <Vector
                            name={t.emissionDirection}
                            axes={xyz}
                            value={draft.lights[id].area.normal}
                            change={(normal) =>
                              update((next) => {
                                const area = next.lights[id].area;
                                if (area) area.normal = normal;
                              })
                            }
                          />
                        </>
                      )}
                      <Vector
                        name={t.position}
                        axes={xyz}
                        value={draft.lights[id].position}
                        change={(value) =>
                          update((next) => {
                            next.lights[id].position = value;
                          })
                        }
                      />
                      <Vector
                        name={t.color}
                        axes={rgb}
                        value={draft.lights[id].color}
                        change={(value) =>
                          update((next) => {
                            next.lights[id].color = value;
                          })
                        }
                      />
                      <Numeric
                        name={t.power}
                        value={draft.lights[id].power_watts}
                        change={(value) =>
                          update((next) => {
                            next.lights[id].power_watts = value;
                          })
                        }
                      />
                    </>
                  )}
                  {tab === "cameras" && (
                    <>
                      <Vector
                        name={t.position}
                        axes={xyz}
                        value={draft.cameras[id].position}
                        change={(value) =>
                          update((next) => {
                            next.cameras[id].position = value;
                          })
                        }
                      />
                      <Vector
                        name={t.target}
                        axes={xyz}
                        value={draft.cameras[id].target}
                        change={(value) =>
                          update((next) => {
                            next.cameras[id].target = value;
                          })
                        }
                      />
                      <Numeric
                        name={t.fov}
                        value={draft.cameras[id].vertical_fov_degrees}
                        change={(value) =>
                          update((next) => {
                            next.cameras[id].vertical_fov_degrees = value;
                          })
                        }
                      />
                    </>
                  )}
                  <button
                    type="button"
                    className="render-icon-button"
                    title={
                      tab === "materials" && usedByOtherGraph(id)
                        ? t.materialInUse
                        : t.remove
                    }
                    aria-label={t.remove}
                    disabled={tab === "materials" && usedByOtherGraph(id)}
                    onClick={() => remove(tab, id)}
                  >
                    <Trash2 size={15} />
                  </button>
                </fieldset>
              ))}
            </>
          )}
          {draft && tab === "materials" && (
            <fieldset>
              <legend>{t.assignment}</legend>
              <select
                aria-label={t.assignment}
                value={selectedObject?.id ?? ""}
                onChange={(event) => setObjectId(event.currentTarget.value)}
              >
                <option value="">{t.none}</option>
                {objects.map((object) => (
                  <option key={object.id} value={object.id}>
                    {object.name} · {object.id}
                  </option>
                ))}
              </select>
              <select
                aria-label={t.materials}
                disabled={!selectedObject}
                value={draft.assignments[objectId] ?? ""}
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  update((next) => {
                    if (value) next.assignments[objectId] = Number(value);
                    else delete next.assignments[objectId];
                  });
                }}
              >
                <option value="">{t.none}</option>
                {Object.keys(draft.materials).map((id) => (
                  <option key={id} value={id}>
                    #{id}
                  </option>
                ))}
              </select>
            </fieldset>
          )}
        </fieldset>
        {error && (
          <p role="alert" className="usd-error">
            {error}
          </p>
        )}
        <div className="usd-actions">
          <button
            type="button"
            className="render-icon-button"
            title={dictionaries[language].undo}
            aria-label={dictionaries[language].undo}
            disabled={busy || !past.length}
            onClick={() => dispatchDraft({ type: "undo" })}
          >
            <Undo2 size={15} />
          </button>
          <button
            type="button"
            className="render-icon-button"
            title={dictionaries[language].redo}
            aria-label={dictionaries[language].redo}
            disabled={busy || !future.length}
            onClick={() => dispatchDraft({ type: "redo" })}
          >
            <Redo2 size={15} />
          </button>
          {error && (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setError("");
                dispatchDraft({ type: "reset", configuration: null });
                setReload((value) => value + 1);
              }}
            >
              {t.reload}
            </button>
          )}
          <button type="button" disabled={busy} onClick={close}>
            {t.close}
          </button>
          <button type="submit" disabled={!draft || busy || choosingHdr}>
            {t.apply}
          </button>
        </div>
      </form>
    </section>
  );
}
