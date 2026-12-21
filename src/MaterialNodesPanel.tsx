import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { Check, SlidersHorizontal, X } from "lucide-react";
import { IconButton } from "./EditorChrome";
import { MaterialGraphEditor, type MaterialGraph } from "./MaterialGraphEditor";
import { desktop } from "./store";
import type { Language } from "./i18n";
import type { PanelProps } from "./panels";

type MaterialNodes = {
  revision: number;
  render_configuration_revision: number;
  material_ids: number[];
  assignments: Record<number, number>;
  graphs: Record<number, MaterialGraph>;
};

const labels = {
  en: {
    material: "Material",
    empty: "No materials",
    loading: "Loading materials…",
    apply: "Apply graph",
    discard: "Discard edits",
    conflict:
      "Materials changed. Discard these edits to view the latest graph.",
  },
  ja: {
    material: "材質",
    empty: "材質がありません",
    loading: "材質を読み込み中…",
    apply: "グラフを適用",
    discard: "変更を破棄",
    conflict:
      "材質が更新されました。編集内容を破棄すると最新のグラフを表示します。",
  },
  zh: {
    material: "材质",
    empty: "暂无材质",
    loading: "正在加载材质…",
    apply: "应用节点图",
    discard: "放弃修改",
    conflict: "材质已更新。放弃当前编辑后可查看最新节点图。",
  },
};

export function MaterialNodesPanel({
  p,
  active,
  language,
  openSettings,
}: {
  p: PanelProps;
  active: boolean;
  language: Language;
  openSettings: () => void;
}) {
  const t = labels[language];
  const version = p.s.render_configuration_revision;
  const selection = p.s.document.selected;
  const [data, setData] = useState<MaterialNodes | null>(null);
  const [choice, setChoice] = useState<{
    selection: number | null;
    material: number;
  } | null>(null);
  const [draft, setDraft] = useState<{
    material: number;
    base: MaterialNodes;
    graph: MaterialGraph | undefined;
  } | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [reload, setReload] = useState(0);

  useEffect(() => {
    if (!active || !desktop) return;
    let cancelled = false;
    invoke<MaterialNodes>("get_material_nodes")
      .then((result) => {
        if (!cancelled) setData(result);
      })
      .catch((failure) => {
        if (!cancelled) setError(String(failure));
      });
    return () => {
      cancelled = true;
    };
  }, [active, version, reload]);

  const shownData = draft?.base ?? data;
  const selectedMaterial =
    choice?.selection === selection ? choice.material : undefined;
  const material =
    draft?.material ??
    (selectedMaterial !== undefined &&
    shownData?.material_ids.includes(selectedMaterial)
      ? selectedMaterial
      : undefined) ??
    shownData?.assignments[selection ?? 0] ??
    shownData?.material_ids[0];
  const stale = shownData?.render_configuration_revision !== version;
  const graph = draft
    ? draft.graph
    : material === undefined
      ? undefined
      : shownData?.graphs[material];

  async function apply() {
    if (!draft || pending || stale) return;
    setPending(true);
    setError("");
    try {
      await invoke("execute", {
        command: {
          type: "set_material_graph",
          material: draft.material,
          graph: draft.graph ?? null,
        },
        baseRevision: draft.base.revision,
      });
      setChoice({ selection, material: draft.material });
      setDraft(null);
      setReload((value) => value + 1);
    } catch (failure) {
      setError(String(failure));
    } finally {
      setPending(false);
    }
  }

  return (
    <div className="material-dock-editor">
      <div className="material-dock-controls">
        <label>
          {t.material}
          <select
            value={material ?? ""}
            disabled={p.disabled || pending || !!draft || !material}
            onChange={(event) =>
              setChoice({
                selection,
                material: Number(event.currentTarget.value),
              })
            }
          >
            {material === undefined && (
              <option value="">{!desktop || data ? t.empty : t.loading}</option>
            )}
            {shownData?.material_ids.map((id) => (
              <option key={id} value={id}>
                #{id}
              </option>
            ))}
          </select>
        </label>
        <IconButton
          icon={SlidersHorizontal}
          label={p.t("renderSettings")}
          disabled={p.disabled}
          onClick={openSettings}
        />
        {draft && (
          <>
            <IconButton
              icon={Check}
              label={t.apply}
              disabled={p.disabled || pending || stale}
              onClick={() => void apply()}
            />
            <IconButton
              icon={X}
              label={t.discard}
              disabled={pending}
              onClick={() => {
                setDraft(null);
                setError("");
              }}
            />
          </>
        )}
      </div>
      {(error || (draft && stale)) && (
        <div className="material-dock-status" role="status">
          {error || t.conflict}
        </div>
      )}
      {shownData && material !== undefined && (
        <fieldset
          disabled={p.disabled || pending || stale}
          className="material-dock-body"
        >
          <MaterialGraphEditor
            key={material}
            graph={graph}
            material={material}
            materialIds={shownData.material_ids}
            language={language}
            embedded
            change={(next) =>
              setDraft({ material, base: shownData, graph: next })
            }
          />
        </fieldset>
      )}
    </div>
  );
}
