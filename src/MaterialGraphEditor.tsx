import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { GitFork, Layers, Plus, Trash2 } from "lucide-react";
import type { Language } from "./i18n";

type MaterialNode =
  | { type: "source"; material: number }
  | { type: "mix"; a: number; b: number; factor: number };

export type MaterialGraph = {
  nodes: Record<number, MaterialNode>;
  output: number;
  positions?: Record<number, Point>;
};

const labels = {
  en: {
    title: "Material nodes",
    move: "Drag node",
    outPort: "Output port",
    inPort: "Input port",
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
    move: "ノードを移動",
    outPort: "出力ポート",
    inPort: "入力ポート",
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
    move: "拖动节点",
    outPort: "输出端口",
    inPort: "输入端口",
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

type Point = [number, number];
type Port = { id: number; socket: "out" | "a" | "b" | "input" };
type GraphDrag =
  | {
      type: "node";
      pointer: number;
      graph: MaterialGraph;
      id: number;
      start: Point;
      grab: Point;
    }
  | { type: "wire"; pointer: number; graph: MaterialGraph; port: Port };
type Preview =
  | { type: "node"; id: number; position: Point }
  | {
      type: "wire";
      port: Port;
      cursor: Point;
      target: Port | null;
      valid: boolean;
    };

const portKey = (port: Port) => `${port.id}-${port.socket}`;
const nodeLimit = 16_384;

function defaultPositions(graph: MaterialGraph): Record<number, Point> {
  const positions: Record<number, Point> = { 0: [370, 70] };
  let source = 0;
  let mix = 0;
  for (const [id, node] of Object.entries(graph.nodes)) {
    positions[Number(id)] =
      node.type === "source"
        ? [18, 18 + source++ * 92]
        : [194, 40 + mix++ * 166];
  }
  return { ...positions, ...graph.positions };
}

function connection(graph: MaterialGraph, first: Port, second: Port) {
  const [source, target] =
    first.socket === "out" ? [first, second] : [second, first];
  if (
    source.socket !== "out" ||
    target.socket === "out" ||
    !graph.nodes[source.id]
  )
    return null;
  if (target.socket === "input")
    return target.id === 0 ? { source, target } : null;
  if (
    graph.nodes[target.id]?.type !== "mix" ||
    dependsOn(graph, source.id, target.id)
  )
    return null;
  return { source, target };
}

export function MaterialGraphEditor({
  graph,
  material,
  materialIds,
  language,
  change,
  embedded = false,
}: {
  graph: MaterialGraph | undefined;
  material: number;
  materialIds: number[];
  language: Language;
  change: (graph: MaterialGraph | undefined) => void;
  embedded?: boolean;
}) {
  const t = labels[language];
  const viewport = useRef<HTMLDivElement>(null);
  const board = useRef<HTMLDivElement>(null);
  const wireCanvas = useRef<HTMLCanvasElement>(null);
  const active = useRef<GraphDrag | null>(null);
  const drawRef = useRef<() => void>(() => {});
  const [preview, setPreview] = useState<Preview | null>(null);
  const positions = graph ? defaultPositions(graph) : {};

  function finishPreview() {
    const drag = active.current;
    active.current = null;
    setPreview(null);
    if (drag && viewport.current?.hasPointerCapture(drag.pointer)) {
      viewport.current.releasePointerCapture(drag.pointer);
    }
  }

  useLayoutEffect(() => {
    if (active.current && active.current.graph !== graph) finishPreview();
    drawRef.current = () => {
      const area = viewport.current;
      const canvas = wireCanvas.current;
      if (!area || !canvas || !graph) return;
      const bounds = canvas.getBoundingClientRect();
      if (!bounds.width || !bounds.height) return;
      const density = window.devicePixelRatio || 1;
      const width = Math.ceil(bounds.width * density);
      const height = Math.ceil(bounds.height * density);
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
      }
      const context = canvas.getContext("2d");
      if (!context) return;
      context.setTransform(density, 0, 0, density, 0, 0);
      context.clearRect(0, 0, bounds.width, bounds.height);
      context.lineWidth = 1.5;
      const ports = new Map(
        Array.from(area.querySelectorAll<HTMLElement>("[data-graph-port]")).map(
          (port) => {
            const rect = port.getBoundingClientRect();
            const point: Point = [
              rect.left + rect.width / 2 - bounds.left,
              rect.top + rect.height / 2 - bounds.top,
            ];
            return [port.dataset.graphPort, point];
          },
        ),
      );
      const connect = (start: Point | undefined, end: Point | undefined) => {
        if (!start || !end) return;
        const [x, y] = start;
        const [tx, ty] = end;
        const bend = Math.max(14, Math.min(160, Math.abs(tx - x) / 2));
        context.beginPath();
        context.moveTo(x, y);
        context.bezierCurveTo(x + bend, y, tx - bend, ty, tx, ty);
        context.stroke();
      };
      const colors = getComputedStyle(area);
      context.strokeStyle = colors.color;
      context.globalAlpha = 0.65;
      for (const [id, node] of Object.entries(graph.nodes)) {
        if (node.type === "mix") {
          connect(ports.get(`${node.a}-out`), ports.get(`${id}-a`));
          connect(ports.get(`${node.b}-out`), ports.get(`${id}-b`));
        }
      }
      connect(ports.get(`${graph.output}-out`), ports.get("0-input"));
      if (preview?.type === "wire") {
        const anchor = ports.get(portKey(preview.port));
        const cursor: Point = [
          preview.cursor[0] - bounds.left,
          preview.cursor[1] - bounds.top,
        ];
        const endpoint = preview.target
          ? (ports.get(portKey(preview.target)) ?? cursor)
          : cursor;
        context.strokeStyle =
          colors.getPropertyValue("--color-accent").trim() || colors.color;
        context.globalAlpha = 1;
        context.setLineDash(preview.target && preview.valid ? [] : [5, 4]);
        if (preview.port.socket === "out") connect(anchor, endpoint);
        else connect(endpoint, anchor);
        context.setLineDash([]);
      }
    };
    drawRef.current();
  }, [graph, preview]);

  useEffect(() => {
    const element = viewport.current;
    const content = board.current;
    if (!element || !content) return;
    const redraw = () => drawRef.current();
    const resize = new ResizeObserver(redraw);
    resize.observe(element);
    resize.observe(content);
    for (const card of content.querySelectorAll(".material-node"))
      resize.observe(card);
    window.addEventListener("resize", redraw);
    const cancel = () => {
      if (active.current) finishPreview();
    };
    window.addEventListener("blur", cancel);
    return () => {
      resize.disconnect();
      window.removeEventListener("resize", redraw);
      window.removeEventListener("blur", cancel);
    };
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
    change({
      ...graph,
      positions,
      nodes: {
        ...graph.nodes,
        [id]:
          kind === "source"
            ? { type: "source", material }
            : { type: "mix", a: graph.output, b: graph.output, factor: 0.5 },
      },
    });
  };
  const updateConnection = (first: Port, second: Port) => {
    const linked = connection(graph, first, second);
    if (!linked) return;
    const { source, target } = linked;
    if (target.socket === "input") {
      if (graph.output !== source.id) change({ ...graph, output: source.id });
      return;
    }
    const node = graph.nodes[target.id];
    if (
      node.type === "mix" &&
      (target.socket === "a" || target.socket === "b") &&
      node[target.socket] !== source.id
    ) {
      update(target.id, { ...node, [target.socket]: source.id });
    }
  };
  const start = (event: ReactPointerEvent, item: { id: number } | Port) => {
    const area = viewport.current;
    const bounds = board.current?.getBoundingClientRect();
    if (
      !area ||
      !bounds ||
      !event.isPrimary ||
      event.button !== 0 ||
      active.current
    )
      return;
    if ("socket" in item) {
      active.current = {
        type: "wire",
        pointer: event.pointerId,
        graph,
        port: item,
      };
      setPreview({
        type: "wire",
        port: item,
        cursor: [event.clientX, event.clientY],
        target: null,
        valid: false,
      });
    } else {
      active.current = {
        type: "node",
        pointer: event.pointerId,
        graph,
        id: item.id,
        start: [event.clientX, event.clientY],
        grab: [
          event.clientX - bounds.left - positions[item.id][0],
          event.clientY - bounds.top - positions[item.id][1],
        ],
      };
    }
    event.preventDefault();
    area.focus({ preventScroll: true });
    area.setPointerCapture(event.pointerId);
  };
  const targetAt = (event: ReactPointerEvent): Port | null => {
    const element = document
      .elementFromPoint(event.clientX, event.clientY)
      ?.closest<HTMLElement>("[data-graph-port]");
    if (!element || !viewport.current?.contains(element)) return null;
    const [id, socket] = (element.dataset.graphPort ?? "").split("-");
    if (
      socket === "out" ||
      socket === "input" ||
      socket === "a" ||
      socket === "b"
    )
      return { id: Number(id), socket };
    return null;
  };
  const dragPosition = (
    drag: Extract<GraphDrag, { type: "node" }>,
    event: ReactPointerEvent,
  ): Point | null => {
    const bounds = board.current?.getBoundingClientRect();
    if (
      !bounds ||
      Math.hypot(event.clientX - drag.start[0], event.clientY - drag.start[1]) <
        3
    )
      return null;
    return [
      Math.min(
        nodeLimit,
        Math.max(12, Math.round(event.clientX - bounds.left - drag.grab[0])),
      ),
      Math.min(
        nodeLimit,
        Math.max(0, Math.round(event.clientY - bounds.top - drag.grab[1])),
      ),
    ];
  };
  const move = (event: ReactPointerEvent) => {
    const drag = active.current;
    if (!drag || drag.pointer !== event.pointerId) return;
    if (drag.type === "node") {
      const position = dragPosition(drag, event);
      setPreview(position ? { type: "node", id: drag.id, position } : null);
    } else {
      const target = targetAt(event);
      setPreview({
        type: "wire",
        port: drag.port,
        cursor: [event.clientX, event.clientY],
        target,
        valid: !!target && !!connection(graph, drag.port, target),
      });
    }
  };
  const end = (event: ReactPointerEvent) => {
    const drag = active.current;
    if (!drag || drag.pointer !== event.pointerId) return;
    finishPreview();
    if (drag.graph !== graph) return;
    if (drag.type === "node") {
      const position = dragPosition(drag, event);
      const original = positions[drag.id];
      if (
        position &&
        (position[0] !== original[0] || position[1] !== original[1])
      ) {
        change({ ...graph, positions: { ...positions, [drag.id]: position } });
      }
    } else {
      const target = targetAt(event);
      if (target) updateConnection(drag.port, target);
    }
  };
  const place = (id: number) => {
    const moving = preview?.type === "node" && preview.id === id;
    const [left, top] = moving ? preview.position : positions[id];
    return { left, top, zIndex: moving ? 2 : undefined };
  };
  const port = (value: Port) => {
    const output = value.socket === "out";
    const key = portKey(value);
    const target =
      preview?.type === "wire" &&
      preview.target &&
      portKey(preview.target) === key;
    return (
      <span
        className={`material-port${output ? " material-port-out" : ""}`}
        data-graph-port={key}
        data-connection-target={
          target ? (preview.valid ? "valid" : "invalid") : undefined
        }
        title={output ? t.outPort : t.inPort}
        onPointerDown={(event) => start(event, value)}
        onClick={(event) => event.preventDefault()}
      />
    );
  };
  const cards = [0, ...entries.map(([id]) => id)].map(place);
  const canvasWidth = Math.max(0, ...cards.map((card) => card.left + 158));
  const canvasHeight = Math.max(200, ...cards.map((card) => card.top + 156));

  const content = (
    <>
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
      <div className="material-graph-frame">
        <canvas ref={wireCanvas} aria-hidden="true" />
        <div
          className="material-graph-viewport"
          ref={viewport}
          tabIndex={0}
          aria-label={t.title}
          onScroll={() => drawRef.current()}
          onPointerMove={move}
          onPointerUp={end}
          onPointerCancel={(event) => {
            if (active.current?.pointer === event.pointerId) finishPreview();
          }}
          onLostPointerCapture={(event) => {
            if (active.current?.pointer === event.pointerId) finishPreview();
          }}
          onKeyDown={(event) => {
            if (!active.current) return;
            if (event.key === "Escape") finishPreview();
            else if (!(event.metaKey || event.ctrlKey)) return;
            else finishPreview();
            event.preventDefault();
            event.stopPropagation();
          }}
        >
          <div
            className="material-graph-board"
            ref={board}
            style={{ width: canvasWidth, height: canvasHeight }}
          >
            {entries.map(([id, node]) => {
              const used =
                graph.output === id ||
                entries.some(
                  ([, candidate]) =>
                    candidate.type === "mix" &&
                    (candidate.a === id || candidate.b === id),
                );
              return (
                <div className="material-node" key={id} style={place(id)}>
                  <header
                    title={t.move}
                    onPointerDown={(event) => {
                      if (!(event.target as Element).closest("button"))
                        start(event, { id });
                    }}
                  >
                    {node.type === "source" ? t.source : t.mix} #{id}
                    <button
                      type="button"
                      title={used ? t.connected : t.delete}
                      aria-label={`${t.delete} #${id}`}
                      disabled={used}
                      onClick={() => {
                        const nodes = { ...graph.nodes };
                        delete nodes[id];
                        const saved = { ...positions };
                        delete saved[id];
                        change({ ...graph, nodes, positions: saved });
                      }}
                    >
                      <Trash2 size={13} />
                    </button>
                  </header>
                  {port({ id, socket: "out" })}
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
                      {(["a", "b"] as const).map((socket) => (
                        <label key={socket}>
                          {port({ id, socket })}
                          {t.input} {socket.toUpperCase()}
                          <select
                            value={node[socket]}
                            onChange={(event) =>
                              updateConnection(
                                {
                                  id: Number(event.currentTarget.value),
                                  socket: "out",
                                },
                                { id, socket },
                              )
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
                          value={
                            Number.isFinite(node.factor) ? node.factor : ""
                          }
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
            <div className="material-node" style={place(0)}>
              <header
                title={t.move}
                onPointerDown={(event) => start(event, { id: 0 })}
              >
                {t.output}
              </header>
              <label>
                {port({ id: 0, socket: "input" })}
                {t.input}
                <select
                  value={graph.output}
                  onChange={(event) =>
                    updateConnection(
                      { id: Number(event.currentTarget.value), socket: "out" },
                      { id: 0, socket: "input" },
                    )
                  }
                >
                  {nodeOptions()}
                </select>
              </label>
            </div>
          </div>
        </div>
      </div>
    </>
  );
  return embedded ? (
    <div className="material-graph material-graph-embedded">{content}</div>
  ) : (
    <details className="material-graph" open>
      <summary>{t.title}</summary>
      {content}
    </details>
  );
}
