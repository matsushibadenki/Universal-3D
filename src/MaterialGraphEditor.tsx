import { useEffect, useRef } from "react";
import { GitFork, Layers, Plus, Trash2 } from "lucide-react";
import type { Language } from "./i18n";

type MaterialNode =
  | { type: "source"; material: number }
  | { type: "mix"; a: number; b: number; factor: number };

export type MaterialGraph = {
  nodes: Record<number, MaterialNode>;
  output: number;
};

const labels = {
  en: {
    title: "Material nodes",
    create: "Create material graph",
    source: "Material",
    mix: "Mix",
    output: "Output",
    factor: "Mix factor",
    input: "Input",
    delete: "Delete node",
    clear: "Remove graph",
    addSource: "Add material node",
    addMix: "Add mix node",
    connected: "Disconnect this node before deleting it",
  },
  ja: {
    title: "マテリアルノード",
    create: "マテリアルグラフを作成",
    source: "材質",
    mix: "ミックス",
    output: "出力",
    factor: "混合率",
    input: "入力",
    delete: "ノードを削除",
    clear: "グラフを削除",
    addSource: "材質ノードを追加",
    addMix: "ミックスノードを追加",
    connected: "接続を外してから削除してください",
  },
  zh: {
    title: "材质节点",
    create: "创建材质图",
    source: "材质",
    mix: "混合",
    output: "输出",
    factor: "混合比例",
    input: "输入",
    delete: "删除节点",
    clear: "删除节点图",
    addSource: "添加材质节点",
    addMix: "添加混合节点",
    connected: "删除前请先断开节点连接",
  },
} as const;

function dependsOn(
  graph: MaterialGraph,
  start: number,
  target: number,
): boolean {
  const pending = [start];
  const visited = new Set<number>();
  while (pending.length) {
    const id = pending.pop()!;
    if (id === target) return true;
    if (visited.has(id)) continue;
    visited.add(id);
    const node = graph.nodes[id];
    if (node?.type === "mix") pending.push(node.a, node.b);
  }
  return false;
}

export function MaterialGraphEditor({
  graph,
  material,
  materialIds,
  language,
  change,
}: {
  graph: MaterialGraph | undefined;
  material: number;
  materialIds: number[];
  language: Language;
  change: (graph: MaterialGraph | undefined) => void;
}) {
  const t = labels[language];
  const grid = useRef<HTMLDivElement>(null);
  const wireCanvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const element = grid.current;
    const canvas = wireCanvas.current;
    if (!graph || !element || !canvas) return;
    const draw = () => {
      const bounds = element.getBoundingClientRect();
      const density = window.devicePixelRatio || 1;
      canvas.width = Math.ceil(bounds.width * density);
      canvas.height = Math.ceil(bounds.height * density);
      const context = canvas.getContext("2d");
      if (!context) return;
      context.scale(density, density);
      context.lineWidth = 1.5;
      const ports = new Map(
        Array.from(
          element.querySelectorAll<HTMLElement>("[data-graph-port]"),
        ).map((port) => [port.dataset.graphPort, port.getBoundingClientRect()]),
      );
      const connect = (id: number, port: string) => {
        const start = ports.get(`${id}-out`);
        const end = ports.get(port);
        if (!start || !end) return;
        const x = start.left + start.width / 2 - bounds.left;
        const y = start.top + start.height / 2 - bounds.top;
        const tx = end.left + end.width / 2 - bounds.left;
        const ty = end.top + end.height / 2 - bounds.top;
        const bend = Math.max(12, Math.abs(tx - x) / 2);
        context.beginPath();
        context.moveTo(x, y);
        context.bezierCurveTo(x + bend, y, tx - bend, ty, tx, ty);
        context.stroke();
      };
      context.strokeStyle = getComputedStyle(element).getPropertyValue("color");
      context.globalAlpha = 0.6;
      for (const [id, node] of Object.entries(graph.nodes)) {
        if (node.type === "mix") {
          connect(node.a, `${id}-a`);
          connect(node.b, `${id}-b`);
        }
      }
      connect(graph.output, "output");
    };
    const resize = new ResizeObserver(draw);
    resize.observe(element);
    for (const card of element.querySelectorAll(".material-node"))
      resize.observe(card);
    draw();
    return () => resize.disconnect();
  }, [graph]);

  if (!graph) {
    return (
      <button
        type="button"
        onClick={() =>
          change({
            nodes: {
              1: { type: "source", material },
              2: {
                type: "source",
                material: materialIds.find((id) => id !== material) ?? material,
              },
              3: { type: "mix", a: 1, b: 2, factor: 0.5 },
            },
            output: 3,
          })
        }
      >
        <GitFork size={14} aria-hidden="true" /> {t.create}
      </button>
    );
  }

  const entries = Object.entries(graph.nodes).map(
    ([id, node]) => [Number(id), node] as const,
  );
  const nodeOptions = (target?: number) =>
    entries.map(
      ([id, node]) =>
        (target === undefined || !dependsOn(graph, id, target)) && (
          <option key={id} value={id}>
            {node.type === "source" ? t.source : t.mix} #{id}
          </option>
        ),
    );
  const update = (id: number, node: MaterialNode) =>
    change({ ...graph, nodes: { ...graph.nodes, [id]: node } });
  const add = (kind: MaterialNode["type"]) => {
    const id = Array.from({ length: 64 }, (_, index) => index + 1).find(
      (key) => !graph.nodes[key],
    );
    if (id === undefined) return;
    update(
      id,
      kind === "source"
        ? { type: "source", material }
        : { type: "mix", a: graph.output, b: graph.output, factor: 0.5 },
    );
  };

  return (
    <details className="material-graph" open>
      <summary>{t.title}</summary>
      <div className="material-graph-toolbar">
        <button
          type="button"
          title={t.addSource}
          aria-label={t.addSource}
          disabled={entries.length >= 64}
          onClick={() => add("source")}
        >
          <Plus size={13} />
          <Layers size={14} />
        </button>
        <button
          type="button"
          title={t.addMix}
          aria-label={t.addMix}
          disabled={entries.length >= 64}
          onClick={() => add("mix")}
        >
          <Plus size={13} />
          <GitFork size={14} />
        </button>
        <button
          type="button"
          title={t.clear}
          aria-label={t.clear}
          onClick={() => change(undefined)}
        >
          <Trash2 size={14} />
        </button>
      </div>
      <div className="material-graph-grid" ref={grid}>
        <canvas ref={wireCanvas} aria-hidden="true" />
        {entries.map(([id, node]) => {
          const used =
            graph.output === id ||
            entries.some(
              ([, candidate]) =>
                candidate.type === "mix" &&
                (candidate.a === id || candidate.b === id),
            );
          return (
            <div className="material-node" key={id}>
              <header>
                {node.type === "source" ? t.source : t.mix} #{id}
                <button
                  type="button"
                  title={used ? t.connected : t.delete}
                  aria-label={`${t.delete} #${id}`}
                  disabled={used}
                  onClick={() => {
                    const nodes = { ...graph.nodes };
                    delete nodes[id];
                    change({ ...graph, nodes });
                  }}
                >
                  <Trash2 size={13} />
                </button>
              </header>
              <span
                className="material-port material-port-out"
                data-graph-port={`${id}-out`}
              />
              {node.type === "source" ? (
                <label>
                  {t.source}
                  <select
                    value={node.material}
                    onChange={(event) =>
                      update(id, {
                        ...node,
                        material: Number(event.currentTarget.value),
                      })
                    }
                  >
                    {materialIds.map((materialId) => (
                      <option key={materialId} value={materialId}>
                        #{materialId}
                      </option>
                    ))}
                  </select>
                </label>
              ) : (
                <>
                  {(["a", "b"] as const).map((port) => (
                    <label key={port}>
                      <span
                        className="material-port"
                        data-graph-port={`${id}-${port}`}
                      />
                      {t.input} {port.toUpperCase()}
                      <select
                        value={node[port]}
                        onChange={(event) =>
                          update(id, {
                            ...node,
                            [port]: Number(event.currentTarget.value),
                          })
                        }
                      >
                        {nodeOptions(id)}
                      </select>
                    </label>
                  ))}
                  <label>
                    {t.factor}
                    <input
                      type="number"
                      value={Number.isFinite(node.factor) ? node.factor : ""}
                      min={0}
                      max={1}
                      step="any"
                      required
                      onChange={(event) =>
                        update(id, {
                          ...node,
                          factor: event.currentTarget.valueAsNumber,
                        })
                      }
                    />
                  </label>
                </>
              )}
            </div>
          );
        })}
        <div className="material-node">
          <header>{t.output}</header>
          <label>
            <span className="material-port" data-graph-port="output" />
            {t.input}
            <select
              value={graph.output}
              onChange={(event) =>
                change({ ...graph, output: Number(event.currentTarget.value) })
              }
            >
              {nodeOptions()}
            </select>
          </label>
        </div>
      </div>
    </details>
  );
}
