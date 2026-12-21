import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Grid2X2, Cpu, Monitor, Scan, RotateCcw, Magnet, Play, Square, Save, Sparkles, Crop, X, Camera, History } from "lucide-react";
import { HistoryControls, type HistoryAction, type RenderHistory } from "./RenderHistoryControls";
import { desktop } from "./store";
import { cancelCurrentLoad } from "./LoadProgress";
import { IconButton, InfoTip } from "./EditorChrome";
import type { PanelProps } from "./panels";
import type { Command } from "./types";
import { clampSplit, defaultSplit, useViewportPreferences, viewportLabels, type ViewKind, type ViewKinds, type ViewSplit } from "./viewportPreferences";

const iprViews = {
  beauty: "iprBeauty",
  albedo: "iprAlbedo",
  normal: "iprNormal",
  depth: "iprDepth",
  samples: "iprSamples",
  variance: "iprVariance",
  composite: "iprComposite",
} as const;
type IprDisplay = { view: keyof typeof iprViews; gains: [number, number, number, number] };
const defaultDisplay: IprDisplay = { view: "beauty", gains: [1, 1, 1, 1] };

type RenderRegion = [number, number, number, number];

function sameIprStatus(previous: IprStatus | null, next: IprStatus) {
  return previous && previous.active === next.active && previous.denoise === next.denoise
    && previous.samples === next.samples && previous.total === next.total && previous.error === next.error
    && previous.display?.view === next.display?.view && previous.display?.gains.join() === next.display?.gains.join()
    && previous.size?.join() === next.size?.join() && previous.region?.join() === next.region?.join();
}

type IprStatus = {
  active: boolean;
  denoise: boolean;
  display?: IprDisplay;
  samples: number;
  total: number;
  size?: [number, number] | null;
  region?: RenderRegion | null;
  error: string | null;
};

type IprExport = {
  width: number;
  height: number;
  min_pixel_samples: number;
  max_pixel_samples: number;
};

type ViewLayout = { four: boolean; views: ViewKinds; split: ViewSplit };
type DividerDrag = { pointer: number; axis: 0 | 1; handle: HTMLDivElement; offset: number };

function paneBounds(bounds: DOMRect, layout: ViewLayout, slot: number) {
  if (!layout.four) return bounds;
  const left = bounds.width * layout.split[0];
  const top = bounds.height * layout.split[1];
  return {
    left: bounds.left + (slot % 2 ? left : 0),
    top: bounds.top + (slot >= 2 ? top : 0),
    width: slot % 2 ? bounds.width - left : left,
    height: slot >= 2 ? bounds.height - top : top,
  };
}

function paneAt(bounds: DOMRect, layout: ViewLayout, x: number, y: number) {
  if (!layout.four) return 0;
  return Number(x - bounds.left >= bounds.width * layout.split[0])
    + 2 * Number(y - bounds.top >= bounds.height * layout.split[1]);
}

type Rect = {
  x: number;
  y: number;
  width: number;
  height: number;
  dpr: number;
  viewportHeight: number;
  visible: boolean;
  views?: ViewLayout;
};
// One native layout request in flight; scrolling/resizing keeps only the newest bounds.
let pendingLayout: {
  rect: Rect;
  waiters: { resolve: () => void; reject: (e: unknown) => void }[];
} | null = null;
let layingOut = false;
async function drainLayout() {
  if (layingOut) return;
  layingOut = true;
  while (pendingLayout) {
    const job = pendingLayout;
    pendingLayout = null;
    try {
      await invoke("set_viewport_rect", { rect: job.rect });
      job.waiters.forEach((w) => w.resolve());
    } catch (error) {
      job.waiters.forEach((w) => w.reject(error));
    }
  }
  layingOut = false;
}
function sendLayout(rect: Rect) {
  return new Promise<void>((resolve, reject) => {
    if (pendingLayout) {
      pendingLayout.rect = rect;
      pendingLayout.waiters.push({ resolve, reject });
    } else pendingLayout = { rect, waiters: [{ resolve, reject }] };
    void drainLayout();
  });
}

const snapLabels = {
  relative: "stepSnap",
  grid: "gridSnap",
  vertex: "vertexSnap",
  edge: "edgeSnap",
  face: "faceSnap",
} as const;

function RegionPicker({ size, label, cancel, commit }: {
  size: [number, number];
  label: string;
  cancel: () => void;
  commit: (region: RenderRegion) => void;
}) {
  const overlay = useRef<HTMLDivElement>(null);
  const start = useRef<{ pointer: number; point: [number, number] } | null>(null);
  const [outline, setOutline] = useState<RenderRegion | null>(null);
  useEffect(() => { overlay.current?.focus(); }, []);

  function area(element: HTMLDivElement) {
    const bounds = element.getBoundingClientRect();
    const scale = Math.min(bounds.width / size[0], bounds.height / size[1]);
    const w = size[0] * scale;
    const h = size[1] * scale;
    return { x: (bounds.width - w) / 2, y: (bounds.height - h) / 2, w, h, bounds };
  }

  function rectangle(element: HTMLDivElement, clientX: number, clientY: number) {
    const a = area(element);
    const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));
    const x = clamp(clientX - a.bounds.left, a.x, a.x + a.w);
    const y = clamp(clientY - a.bounds.top, a.y, a.y + a.h);
    const [left, top] = start.current!.point;
    const rect: RenderRegion = [Math.min(left, x), Math.min(top, y), Math.max(left, x), Math.max(top, y)];
    return { rect, a };
  }

  return <div ref={overlay} className="ipr-region-picker" tabIndex={0} aria-label={label}
    onKeyDown={(event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        cancel();
      }
    }}
    onPointerDown={(event) => {
      event.stopPropagation();
      if (event.button !== 0 || start.current) return;
      const { bounds, x, y, w, h } = area(event.currentTarget);
      const point: [number, number] = [event.clientX - bounds.left, event.clientY - bounds.top];
      if (w === 0 || h === 0 || point[0] < x || point[0] > x + w || point[1] < y || point[1] > y + h) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      start.current = { pointer: event.pointerId, point };
    }}
    onPointerMove={(event) => {
      if (start.current?.pointer === event.pointerId) {
        event.stopPropagation();
        setOutline(rectangle(event.currentTarget, event.clientX, event.clientY).rect);
      }
    }}
    onPointerUp={(event) => {
      if (start.current?.pointer !== event.pointerId) return;
      event.stopPropagation();
      const { rect: [x0, y0, x1, y1], a } = rectangle(event.currentTarget, event.clientX, event.clientY);
      start.current = null;
      setOutline(null);
      if (x1 - x0 < 4 || y1 - y0 < 4 || a.w === 0 || a.h === 0) return;
      const unit = (v: number) => Math.max(0, Math.min(1, v));
      commit([unit((x0 - a.x) / a.w), unit((y0 - a.y) / a.h), unit((x1 - a.x) / a.w), unit((y1 - a.y) / a.h)]);
    }}
    onLostPointerCapture={() => { start.current = null; setOutline(null); }}
  >
    {outline && <span className="ipr-region-outline" style={{
      left: outline[0], top: outline[1], width: outline[2] - outline[0], height: outline[3] - outline[1],
    }} />}
  </div>;
}

export function Viewport({ p }: { p: PanelProps }) {
  const canvas = useRef<HTMLDivElement>(null);
  const [ready, setReady] = useState(false);
  const [ipr, setIpr] = useState<IprStatus | null>(null);
  const [iprBusy, setIprBusy] = useState(false);
  const [cpuRendering, setCpuRendering] = useState(false);
  const [exportingIpr, setExportingIpr] = useState(false);
  const [iprExport, setIprExport] = useState<IprExport | null>(null);
  const [iprExportError, setIprExportError] = useState("");
  const [selectingRegion, setSelectingRegion] = useState(false);
  const [history, setHistory] = useState<RenderHistory | null>(null);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [historyError, setHistoryError] = useState("");
  const {
    preferences: { four, quad, single, split },
    change: changeViewport,
    saveError: viewportPreferenceError,
  } = useViewportPreferences();
  const [splitPreview, setSplitPreview] = useState<ViewSplit | null>(null);
  const dividerDrag = useRef<DividerDrag | null>(null);
  const [activePane, setActivePane] = useState(1);
  const [presentedLayout, setPresentedLayout] = useState("");
  const resolveView = (kind: ViewKind): ViewKind =>
    kind === "camera" && !p.s.render_camera ? "perspective" : kind;
  const layout: ViewLayout = {
    four,
    split: four ? splitPreview ?? split : defaultSplit,
    views: four
      ? [resolveView(quad[0]), resolveView(quad[1]), resolveView(quad[2]), resolveView(quad[3])]
      : [resolveView(single), "perspective", "perspective", "perspective"],
  };
  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const layoutKey = JSON.stringify(layout);
  const layoutChanging = ready && presentedLayout !== layoutKey;
  const supportsIpr = !four && (layout.views[0] === "perspective" || layout.views[0] === "camera");
  const comparing = !!history?.comparison;
  useEffect(() => {
    if (!ready || !desktop) return;
    let active = true;
    void invoke<RenderHistory>("update_render_history", { action: { type: "get" } })
      .then((next) => { if (active) setHistory(next); })
      .catch((failure) => { if (active) setHistoryError(String(failure)); });
    return () => { active = false; };
  }, [ready]);

  async function actHistory(action: HistoryAction) {
    if (historyBusy) return;
    setSelectingRegion(false);
    setHistoryBusy(true);
    setHistoryError("");
    try {
      setHistory(await invoke<RenderHistory>("update_render_history", { action }));
    } catch (failure) {
      setHistoryError(String(failure));
    } finally {
      setHistoryBusy(false);
    }
  }

  function toggleHistory() {
    if (comparing) {
      void actHistory({ type: "live" });
      return;
    }
    const latest = history?.entries[0];
    if (latest) void actHistory({
      type: "show",
      left: { id: latest.id, variant: "raw" },
      right: { id: latest.id, variant: "denoised" },
    });
  }

  const iprGeneration = useRef(0);
  useEffect(() => {
    if (!ready || !desktop || iprBusy || comparing) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const generation = iprGeneration.current;
    async function poll() {
      try {
        const status = await invoke<IprStatus>("poll_viewport_ipr");
        if (disposed || generation !== iprGeneration.current) return;
        setIpr((previous) => sameIprStatus(previous, status) ? previous : status);
        if (status.active) {
          timer = setTimeout(poll, status.samples < status.total ? 40 : 300);
        }
      } catch (failure) {
        if (!disposed && generation === iprGeneration.current) {
          setIpr({ active: false, denoise: false, samples: 0, total: 0, error: String(failure) });
        }
      }
    }
    void poll();
    return () => { disposed = true; clearTimeout(timer); };
  }, [ready, iprBusy, comparing]);

  async function toggleIpr() {
    setSelectingRegion(false);
    iprGeneration.current++;
    setIprBusy(true);
    try {
      setIpr(await invoke<IprStatus>("set_viewport_ipr", { enabled: !ipr?.active }));
    } catch (failure) {
      setIpr({ active: false, denoise: false, samples: 0, total: 0, error: String(failure) });
    } finally {
      setIprBusy(false);
    }
  }
  async function toggleDenoise() {
    if (!ipr?.active || iprBusy) return;
    iprGeneration.current++;
    setIprBusy(true);
    try {
      setIpr(await invoke<IprStatus>("set_viewport_denoise", { enabled: !ipr.denoise }));
    } catch (failure) {
      setIpr((current) => current && { ...current, error: String(failure) });
    } finally {
      setIprBusy(false);
    }
  }

  async function setRegion(region: RenderRegion | null) {
    setSelectingRegion(false);
    iprGeneration.current++;
    setIprBusy(true);
    try {
      setIpr(await invoke<IprStatus>("set_viewport_ipr_region", { region }));
    } catch (failure) {
      setIpr((current) => current && { ...current, error: String(failure) });
    } finally {
      setIprBusy(false);
    }
  }

  async function updateIprDisplay(display: IprDisplay) {
    if (!ipr?.active || iprBusy) return;
    iprGeneration.current++;
    setIprBusy(true);
    try {
      setIpr(await invoke<IprStatus>("set_viewport_ipr_display", { display }));
    } catch (failure) {
      setIpr((current) => current && { ...current, error: String(failure) });
    } finally {
      setIprBusy(false);
    }
  }

  async function exportIpr(cpu = false) {
    const setBusy = cpu ? setCpuRendering : setExportingIpr;
    setBusy(true);
    setIprExport(null);
    setIprExportError("");
    try {
      setIprExport(await invoke<IprExport | null>(cpu ? "render_cpu_hdr" : "export_viewport_ipr"));
    } catch (failure) {
      setIprExportError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [dragging, setDragging] = useState(false);
  const [snapHeld, setSnapHeld] = useState(false);
  const snapKey = useRef(false);
  const vertexKey = useRef(false);
  const [vertexHeld, setVertexHeld] = useState(false);
  const vertexKeyRef = useRef<(held: boolean) => void>(() => {});
  const snapKeyRef = useRef<(held: boolean) => void>(() => {});
  const settings = p.s.transform_settings;
  const tool = p.s.tool === "select" ? "move" : p.s.tool;
  const space = settings[`${tool}_space`];
  const step = settings[`${tool}_step`];
  const steps =
    tool === "rotate"
      ? [1, 5, 15, 30, 45, 90]
      : tool === "scale"
        ? [0.01, 0.05, 0.1, 0.25, 0.5]
        : [0.1, 0.25, 0.5, 1, 5, 10];
  const requestLayout = useRef<() => void>(() => {});
  const gesture = useRef<{
    id: number;
    x: number;
    y: number;
    token?: string;
    left: number;
    top: number;
    width: number;
    height: number;
    view: ViewKind;
    travel: number;
    mode?: "orbit" | "pan" | "dolly";
  } | null>(null);
  const activeToken = useRef<string | null>(null);
  const cancelRef = useRef<() => void>(() => {});
  const commands = useRef<Command[]>([]);
  const sending = useRef(false);
  const mounted = useRef(true);
  const embeddedPlatform = /Mac/.test(navigator.userAgent);

  async function drain() {
    if (sending.current) return;
    sending.current = true;
    while (commands.current.length) {
      const command = commands.current.shift()!;
      try {
        await invoke("execute", {
          command,
          baseRevision: command.editBaseRevision,
          targetId: command.editTargetId,
        });
        if (
          command.type === "transform_end" &&
          activeToken.current === command.token
        )
          activeToken.current = null;
      } catch (e) {
        if (mounted.current && !String(e).includes("LOAD_CANCELLED")) setError(String(e));
        commands.current = [];
        const token = activeToken.current;
        activeToken.current = null;
        if (token)
          await invoke("execute", {
            command: { type: "transform_end", token, cancel: true },
          }).catch(() => {});
        gesture.current = null;
        if (mounted.current) setDragging(false);
      }
    }
    sending.current = false;
  }
  function send(command: Command) {
    if (!ready) return;
    const last = commands.current.at(-1);
    if (
      command.type === "navigate" &&
      last?.type === "navigate" &&
      last.mode === command.mode &&
      last.height === command.height && last.view === command.view
    ) {
      last.dx = Number(last.dx) + Number(command.dx);
      last.dy = Number(last.dy) + Number(command.dy);
    } else if (
      command.type === "transform_update" &&
      last?.type === "transform_update" &&
      last.token === command.token &&
      last.snap_toggle === command.snap_toggle &&
      last.vertex_snap === command.vertex_snap &&
      (last.points as number[][]).length +
        (command.points as number[][]).length <=
        256
    ) {
      // Rotations need every angular crossing; keep the path while batching IPC.
      (last.points as number[][]).push(...(command.points as number[][]));
    } else commands.current.push(command);
    void drain();
  }
  snapKeyRef.current = (held) => {
    if (snapKey.current === held) return;
    snapKey.current = held;
    setSnapHeld(held);
    const g = gesture.current;
    if (g?.token && g.travel >= 4)
      send({
        type: "transform_update",
        token: g.token,
        points: [[g.x - g.left, g.y - g.top]],
        snap_toggle: held,
        vertex_snap: vertexKey.current,
      });
  };
  vertexKeyRef.current = (held) => {
    if (vertexKey.current === held) return;
    vertexKey.current = held;
    setVertexHeld(held);
    const g = gesture.current;
    if (g?.token && g.travel >= 4)
      send({
        type: "transform_update",
        token: g.token,
        points: [[g.x - g.left, g.y - g.top]],
        snap_toggle: snapKey.current,
        vertex_snap: held,
      });
  };
  function cancelGesture() {
    const token = activeToken.current;
    if (token) send({ type: "transform_end", token, cancel: true });
    gesture.current = null;
    setDragging(false);
  }
  cancelRef.current = cancelGesture;
  function frameSelection() {
    const bounds = canvas.current?.getBoundingClientRect();
    if (!bounds || bounds.height <= 0 || layoutChanging) return;
    const slot = four ? activePane : 0;
    if (layout.views[slot] === "camera") return;
    const pane = paneBounds(bounds, layout, slot);
    send({ type: "frame_selection", aspect: pane.width / pane.height });
  }
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      const token = activeToken.current;
      commands.current = token
        ? [{ type: "transform_end", token, cancel: true }]
        : [];
      void drain();
    };
  }, []);
  useEffect(() => {
    const cancel = () => {
      snapKey.current = false;
      setSnapHeld(false);
      vertexKey.current = false;
      setVertexHeld(false);
      cancelRef.current();
    };
    const keyDown = (e: KeyboardEvent) => {
      if (
        !["j", "v"].includes(e.key.toLowerCase()) ||
        e.repeat ||
        e.isComposing ||
        e.altKey ||
        e.ctrlKey ||
        e.metaKey ||
        (e.target as HTMLElement).closest(
          "input,select,textarea,[contenteditable=true]",
        )
      )
        return;
      e.preventDefault();
      if (e.key.toLowerCase() === "v") vertexKeyRef.current(true);
      else snapKeyRef.current(true);
    };
    const keyUp = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "j") snapKeyRef.current(false);
      if (e.key.toLowerCase() === "v") vertexKeyRef.current(false);
    };
    const hidden = () => {
      if (document.hidden) cancel();
    };
    window.addEventListener("keydown", keyDown);
    window.addEventListener("keyup", keyUp);
    window.addEventListener("blur", cancel);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      window.removeEventListener("keydown", keyDown);
      window.removeEventListener("keyup", keyUp);
      window.removeEventListener("blur", cancel);
      document.removeEventListener("visibilitychange", hidden);
    };
  }, []);
  useEffect(() => {
    if (!desktop || !embeddedPlatform) return;
    let disposed = false;
    let last = "";
    const node = canvas.current!;
    const schedule = () => {
      // Native windows also resize while WKWebView suspends animation frames in the background.
      // ResizeObserver already batches layout; the IPC queue coalesces overlapping requests.
      if (disposed) return;
      const r = node.getBoundingClientRect();
      const rect: Rect = {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
        dpr: devicePixelRatio,
        viewportHeight: innerHeight,
        visible: !document.hidden && r.width > 0 && r.height > 0,
        views: layoutRef.current,
      };
      const signature = JSON.stringify(rect);
      if (signature === last) return;
      if (last && (activeToken.current || gesture.current)) cancelRef.current();
      last = signature;
      void sendLayout(rect)
        .then(() => {
          if (disposed) return;
          document.documentElement.classList.add("gpu-embedded");
          setPresentedLayout(JSON.stringify(rect.views));
          setReady(true);
          setError("");
        })
        .catch((e) => {
          if (!disposed) {
            last = "";
            setError(String(e));
            setReady(false);
            document.documentElement.classList.remove("gpu-embedded");
          }
        });
    };
    requestLayout.current = schedule;
    const observer = new ResizeObserver(schedule);
    observer.observe(node);
    observer.observe(document.documentElement);
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", schedule, true);
    document.addEventListener("visibilitychange", schedule);
    window.visualViewport?.addEventListener("resize", schedule);
    window.visualViewport?.addEventListener("scroll", schedule);
    // OS DPI changes and panel-focus requests also invalidate the last CSS bounds.
    const listeners = [
      listen("viewport-layout-needed", () => {
        if (activeToken.current) cancelRef.current();
        last = "";
        requestLayout.current();
      }),
      listen("viewport-focus", () => {
        node.focus();
        requestLayout.current();
      }),
    ];
    schedule();
    return () => {
      disposed = true;
      observer.disconnect();
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      document.removeEventListener("visibilitychange", schedule);
      window.visualViewport?.removeEventListener("resize", schedule);
      window.visualViewport?.removeEventListener("scroll", schedule);
      listeners.forEach(
        (promise) =>
          void promise.then((unlisten) => unlisten()).catch(() => {}),
      );
      document.documentElement.classList.remove("gpu-embedded");
      void sendLayout({
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        dpr: 1,
        viewportHeight: innerHeight,
        visible: false,
      }).catch(() => {});
    };
  }, [attempt, embeddedPlatform]);
  // Passive wheel handlers cannot prevent page scrolling while dollying the camera.
  useEffect(() => {
    const node = canvas.current!;
    const wheel = (e: WheelEvent) => {
      if (!ready || comparing || layoutChanging ||
        (e.target as HTMLElement).closest(".viewport-view-select")) return;
      e.preventDefault();
      if (activeToken.current) return;
      const bounds = node.getBoundingClientRect();
      const slot = paneAt(bounds, layout, e.clientX, e.clientY);
      const view = layout.views[slot];
      if (view === "camera" && !ipr?.active) return;
      node.focus();
      if (four) setActivePane(slot);
      const height = paneBounds(bounds, layout, slot).height;
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? height : 1;
      send({
        type: "navigate",
        mode: "dolly",
        dx: 0,
        dy: Math.max(-200, Math.min(200, e.deltaY * unit)) * 0.25,
        height,
        view: ipr?.active ? "perspective" : view,
      });
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, [ready, comparing, layoutKey, layoutChanging, ipr?.active]);
  useEffect(() => {
    requestLayout.current();
  });
  function finishDivider() {
    const drag = dividerDrag.current;
    dividerDrag.current = null;
    if (drag?.handle.hasPointerCapture(drag.pointer)) drag.handle.releasePointerCapture(drag.pointer);
    setSplitPreview(null);
  }

  function dividerValue(axis: 0 | 1, clientX: number, clientY: number, offset: number) {
    const bounds = canvas.current?.getBoundingClientRect();
    const size = axis === 0 ? bounds?.width : bounds?.height;
    if (!bounds || !size) return layout.split[axis];
    return clampSplit((axis === 0 ? clientX - bounds.left - offset : clientY - bounds.top - offset) / size);
  }

  function resizeDivider(axis: 0 | 1, value: number, commit: boolean) {
    const next: ViewSplit = [...split];
    next[axis] = clampSplit(value);
    if (commit) {
      changeViewport({ split: next });
    } else setSplitPreview(next);
  }

  function divider(axis: 0 | 1) {
    const vertical = axis === 0;
    return (
      <div
        className={`viewport-divider viewport-divider-${vertical ? "vertical" : "horizontal"}`}
        role="separator"
        aria-label={p.t(vertical ? "viewportColumnSplit" : "viewportRowSplit")}
        aria-orientation={vertical ? "vertical" : "horizontal"}
        aria-valuemin={15}
        aria-valuemax={85}
        aria-valuenow={Math.round(layout.split[axis] * 100)}
        tabIndex={0}
        style={vertical ? { left: `${layout.split[0] * 100}%` } : { top: `${layout.split[1] * 100}%` }}
        onPointerDown={(event) => {
          event.stopPropagation();
          if (event.button !== 0 || !event.isPrimary || dividerDrag.current || gesture.current) return;
          const bounds = canvas.current?.getBoundingClientRect();
          if (!bounds) return;
          const offset = vertical
            ? event.clientX - bounds.left - bounds.width * layout.split[0]
            : event.clientY - bounds.top - bounds.height * layout.split[1];
          dividerDrag.current = { pointer: event.pointerId, axis, handle: event.currentTarget, offset };
          event.preventDefault();
          event.currentTarget.focus({ preventScroll: true });
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          event.stopPropagation();
          const drag = dividerDrag.current;
          if (drag?.pointer === event.pointerId && drag.axis === axis) {
            resizeDivider(axis, dividerValue(axis, event.clientX, event.clientY, drag.offset), false);
          }
        }}
        onPointerUp={(event) => {
          event.stopPropagation();
          const drag = dividerDrag.current;
          if (drag?.pointer !== event.pointerId) return;
          const value = dividerValue(axis, event.clientX, event.clientY, drag.offset);
          if (Math.abs(value - split[axis]) > 0.0001) resizeDivider(axis, value, true);
          finishDivider();
        }}
        onPointerCancel={(event) => {
          event.stopPropagation();
          if (dividerDrag.current?.pointer === event.pointerId) finishDivider();
        }}
        onLostPointerCapture={(event) => {
          event.stopPropagation();
          if (dividerDrag.current?.pointer === event.pointerId) finishDivider();
        }}
        onBlur={() => { if (dividerDrag.current?.axis === axis) finishDivider(); }}
        onKeyDown={(event) => {
          const backward = vertical ? "ArrowLeft" : "ArrowUp";
          const forward = vertical ? "ArrowRight" : "ArrowDown";
          if (event.key === "Escape" && dividerDrag.current) finishDivider();
          else if (event.key === backward || event.key === forward) {
            if (!dividerDrag.current) {
              resizeDivider(axis, split[axis] + (event.key === backward ? -0.025 : 0.025), true);
            }
          } else return;
          event.preventDefault();
          event.stopPropagation();
        }}
      />
    );
  }

  const display = ipr?.display ?? defaultDisplay;
  return (
    <>
      <div className="viewport-toolbar">
        <IconButton
          icon={Grid2X2}
          label={p.t(four ? "viewportSingle" : "viewportFour")}
          aria-pressed={four}
          disabled={comparing || !!ipr?.active || iprBusy || layoutChanging || dragging || !!splitPreview || p.s.dragging}
          onClick={() => {
            changeViewport(four ? { four: false, single: quad[activePane] } : { four: true });
          }}
        />
        <IconButton
          icon={Scan}
          label={`${p.t("frameSelected")} (F)`}
          disabled={!ready || layoutChanging || p.s.document.selected === null || layout.views[four ? activePane : 0] === "camera"}
          onClick={frameSelection}
        />
        <IconButton
          icon={RotateCcw}
          label={p.t("reset")}
          disabled={!ready}
          onClick={() => send({ type: "camera_reset" })}
        />
        <select
          className="transform-setting"
          aria-label={p.t("coordinateSpace")}
          title={p.t("coordinateSpace")}
          value={space}
          disabled={!ready || p.s.dragging}
          onChange={(e) =>
            void p.execute({ type: "set_space", space: e.target.value })
          }
        >
          <option value="world">{p.t("worldSpace")}</option>
          <option value="local">{p.t("localSpace")}</option>
        </select>
        <IconButton
          icon={Magnet}
          label={`${p.t(tool === "move" ? snapLabels[settings.move_snap] : "stepSnap")} (J)`}
          aria-pressed={
            (tool === "move" && vertexHeld) || settings.snap !== snapHeld
          }
          disabled={!ready || p.s.dragging}
          onClick={() =>
            void p.execute({ type: "set_snap", enabled: !settings.snap })
          }
        />
        {tool === "move" && (
          <select
            className="transform-setting"
            aria-label={p.t("moveSnapMode")}
            title={p.t("moveSnapMode")}
            value={settings.move_snap}
            disabled={!ready || p.s.dragging}
            onChange={(e) =>
              void p.execute({ type: "set_move_snap", mode: e.target.value })
            }
          >
            <option value="relative">{p.t("relativeSnap")}</option>
            <option value="grid" disabled={space !== "world"}>
              {p.t("absoluteGrid")}
            </option>
            <option value="vertex">{p.t("vertexSnap")}</option>
            <option value="edge">{p.t("edgeSnap")}</option>
            <option value="face">{p.t("faceSnap")}</option>
          </select>
        )}
        <select
          className="transform-setting"
          aria-label={p.t("snapStep")}
          title={p.t("snapStep")}
          value={step}
          disabled={
            !ready ||
            p.s.dragging ||
            (tool === "move" &&
              ["vertex", "edge", "face"].includes(settings.move_snap))
          }
          onChange={(e) =>
            void p.execute({
              type: "set_snap_step",
              tool,
              step: Number(e.target.value),
            })
          }
        >
          {(steps.includes(step)
            ? steps
            : [...steps, step].sort((a, b) => a - b)
          ).map((value) => (
            <option key={value} value={value}>
              {tool === "scale"
                ? `${Math.round(value * 100)}%`
                : tool === "rotate"
                  ? `${value}°`
                  : value}
            </option>
          ))}
        </select>
        <InfoTip
          label={p.t("snapInfo")}
          text={p.t(
            tool === "move" && ["edge", "face"].includes(settings.move_snap)
              ? "surfaceSnapHelp"
              : "snapHelp",
          )}
        />
        <IconButton
          icon={ipr?.active ? Square : Play}
          label={p.t(ipr?.active ? "iprStop" : "iprStart")}
          aria-pressed={ipr?.active ?? false}
          disabled={comparing || !ready || (!supportsIpr && !ipr?.active) || layoutChanging || iprBusy || p.s.dragging}
          onClick={() => void toggleIpr()}
        />
        <IconButton
          icon={Sparkles}
          label={p.t("iprDenoise")}
          aria-pressed={ipr?.denoise ?? false}
          disabled={comparing || !ready || !ipr?.active || iprBusy}
          onClick={() => void toggleDenoise()}
        />
        <IconButton
          icon={Crop}
          label={p.t("iprRegion")}
          aria-pressed={selectingRegion}
          disabled={comparing || !ready || !ipr?.active || !ipr.size || iprBusy}
          onClick={() => setSelectingRegion((selecting) => !selecting)}
        />
        {ipr?.region && <IconButton
          icon={X}
          label={p.t("iprRegionClear")}
          disabled={comparing || iprBusy}
          onClick={() => void setRegion(null)}
        />}
        {ipr?.active && (
          <select className="transform-setting" aria-label={p.t("iprChannel")} title={p.t("iprChannel")}
            value={display.view} disabled={comparing || iprBusy} onChange={(event) => {
              const view = event.currentTarget.value as IprDisplay["view"];
              void updateIprDisplay({ ...display, view });
            }}>
            {(Object.keys(iprViews) as IprDisplay["view"][]).map((view) => (
              <option key={view} value={view}>{p.t(iprViews[view])}</option>
            ))}
          </select>
        )}
        {ipr?.active && <span title={p.t("iprPasses")}>{ipr.samples}/{ipr.total}</span>}
        <IconButton
          icon={cpuRendering ? Square : Cpu}
          label={p.t(cpuRendering ? "cpuCancel" : "cpuRender")}
          disabled={!desktop || exportingIpr || (!cpuRendering && p.s.dragging)}
          onClick={() => {
            if (cpuRendering) {
              void invoke("cancel_cpu_render").catch((error) => setIprExportError(String(error)));
            } else {
              void exportIpr(true);
            }
          }}
        />
        <IconButton
          icon={Save}
          label={p.t(exportingIpr ? "iprExporting" : "iprExport")}
          disabled={comparing || !ready || !ipr?.active || ipr.samples === 0 || exportingIpr || cpuRendering || iprBusy || p.s.dragging}
          onClick={() => void exportIpr()}
        />
        {iprExport && <span role="status" title={`${iprExport.width} × ${iprExport.height} · ${iprExport.min_pixel_samples}–${iprExport.max_pixel_samples} ${p.t("iprSamples")}`}>
          {p.t("iprExported")}
        </span>}
        {iprExportError && <InfoTip label={p.t("iprFailed")} text={iprExportError} />}
        {ipr?.error && <InfoTip label={p.t("iprFailed")} text={ipr.error} />}
        <IconButton icon={Camera} label={p.t("historyCapture")}
          disabled={comparing || !ready || historyBusy || !ipr?.active || ipr.samples === 0}
          onClick={() => void actHistory({ type: "capture" })} />
        <IconButton icon={History} label={p.t(comparing ? "historyLive" : "historyCompare")}
          aria-pressed={comparing} disabled={!ready || historyBusy || !history?.entries.length}
          onClick={toggleHistory} />
        {!!history?.entries.length && <span title={p.t("historySnapshot")}>{history.entries.length}</span>}
        {historyError && <InfoTip label={p.t("historyCompare")} text={historyError} />}
        <span>{p.t(ready ? "embedded" : "notConnected")}</span>
        {viewportPreferenceError && <InfoTip label={p.t("viewportError")} text={viewportPreferenceError} />}
        <InfoTip label={p.t("info")} text={p.t("viewportHelp")} />
      </div>
      {history?.comparison && <HistoryControls history={history} busy={historyBusy} t={p.t} act={(action) => void actHistory(action)} />}
      {!comparing && ipr?.active && display.view === "composite" && (
        <div className="ipr-light-groups" role="group" aria-label={p.t("iprComposite")}>
          {display.gains.map((gain, group) => (
            <label key={group} title={`${p.t("lightGroup")} ${group + 1}`}>
              <span>G{group + 1}</span>
              <input key={gain} type="number" min={0} max={8} step={0.1}
                defaultValue={gain} disabled={iprBusy} aria-label={`${p.t("lightGroup")} ${group + 1}`}
                onKeyDown={(event) => {
                  if (event.key === "Enter") event.currentTarget.blur();
                }}
                onBlur={(event) => {
                  const value = event.currentTarget.valueAsNumber;
                  if (!Number.isFinite(value) || value < 0 || value > 8) {
                    event.currentTarget.value = String(gain);
                    return;
                  }
                  if (value === gain) return;
                  const gains: IprDisplay["gains"] = [...display.gains];
                  gains[group] = value;
                  void updateIprDisplay({ ...display, gains });
                }} />
            </label>
          ))}
        </div>
      )}
      <div
        className={`gpu-canvas ${ready ? "ready" : ""} ${dragging ? "dragging" : ""}`}
        ref={canvas}
        tabIndex={0}
        role="region"
        aria-label={p.t("viewport")}
        aria-keyshortcuts="Q W E R J V F Escape Shift+Space"
        onContextMenu={(e) => {
          if (ready) e.preventDefault();
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            void cancelCurrentLoad("snap").catch(() => {});
            cancelGesture();
            return;
          }
          if (comparing || activeToken.current) return;
          if (
            e.key.toLowerCase() === "f" &&
            !e.altKey &&
            !e.metaKey &&
            !e.ctrlKey &&
            !e.nativeEvent.isComposing
          ) {
            e.preventDefault();
            frameSelection();
          }
        }}
        onPointerDown={(e) => {
          if ((e.target as HTMLElement).closest(".viewport-view-select") ||
              !ready || comparing || layoutChanging || gesture.current ||
              (!e.altKey && (e.button !== 0 || ipr?.active))) return;
          const canvasBounds = e.currentTarget.getBoundingClientRect();
          const slot = paneAt(canvasBounds, layout, e.clientX, e.clientY);
          const view = ipr?.active ? "perspective" : layout.views[slot];
          if (view === "camera" && e.altKey) return;
          const bounds = paneBounds(canvasBounds, layout, slot);
          if (four) setActivePane(slot);
          e.preventDefault();
          e.currentTarget.focus();
          e.currentTarget.setPointerCapture(e.pointerId);
          const mode = e.altKey
            ? e.button === 0
              ? view === "perspective" ? "orbit" : "pan"
              : e.button === 1
                ? "pan"
                : e.button === 2
                  ? "dolly"
                  : undefined
            : undefined;
          const token =
            !mode && view === "perspective" && p.s.tool !== "select" ? crypto.randomUUID() : undefined;
          if (token) {
            activeToken.current = token;
            send({
              type: "transform_begin",
              editBaseRevision: p.s.revision,
              editTargetId: p.s.document.selected,
              token,
              x: e.clientX - bounds.left,
              y: e.clientY - bounds.top,
              width: bounds.width,
              height: bounds.height,
              vertex_snap: vertexKey.current,
            });
          }
          gesture.current = {
            id: e.pointerId,
            x: e.clientX,
            y: e.clientY,
            token,
            left: bounds.left,
            top: bounds.top,
            width: bounds.width,
            height: bounds.height,
            view,
            travel: 0,
            mode,
          };
          setDragging(Boolean(mode || token));
        }}
        onPointerMove={(e) => {
          const g = gesture.current;
          if (!g || g.id !== e.pointerId) return;
          const dx = e.clientX - g.x,
            dy = e.clientY - g.y;
          g.x = e.clientX;
          g.y = e.clientY;
          g.travel += Math.hypot(dx, dy);
          if (g.token && g.travel >= 4 && (dx || dy))
            send({
              type: "transform_update",
              token: g.token,
              points: [[e.clientX - g.left, e.clientY - g.top]],
              snap_toggle: snapKey.current,
              vertex_snap: vertexKey.current,
            });
          if (g.mode && (dx || dy))
            send({
              type: "navigate",
              mode: g.mode,
              dx,
              dy,
              height: g.height,
              view: g.view,
            });
        }}
        onPointerUp={(e) => {
          const g = gesture.current;
          if (!g || g.id !== e.pointerId) return;
          if (g.token) {
            if (g.travel >= 4)
              send({
                type: "transform_update",
                token: g.token,
                points: [[e.clientX - g.left, e.clientY - g.top]],
                snap_toggle: snapKey.current,
                vertex_snap: vertexKey.current,
              });
            send({ type: "transform_end", token: g.token, cancel: false });
          }
          if (!g.token && !g.mode && g.travel < 4) {
            send({
              type: "viewport_pick",
              x: ((e.clientX - g.left) / g.width) * 2 - 1,
              y: 1 - ((e.clientY - g.top) / g.height) * 2,
              aspect: g.width / g.height,
              view: g.view,
            });
          }
          gesture.current = null;
          setDragging(false);
          e.currentTarget.releasePointerCapture(e.pointerId);
        }}
        onLostPointerCapture={() => {
          if (gesture.current) cancelGesture();
        }}
        onPointerCancel={cancelGesture}
      >
        {!ipr?.active && !comparing && (
          <div className={`viewport-panes${four ? " viewport-panes-four" : ""}`}
            style={four ? {
              gridTemplateColumns: `minmax(0, ${layout.split[0]}fr) minmax(0, ${1 - layout.split[0]}fr)`,
              gridTemplateRows: `minmax(0, ${layout.split[1]}fr) minmax(0, ${1 - layout.split[1]}fr)`,
            } : undefined}>
            {layout.views.slice(0, four ? 4 : 1).map((kind, slot) => (
              <div className="viewport-pane" key={slot} data-active={four && slot === activePane}>
                <select
                  className="viewport-view-select"
                  aria-label={`${p.t("viewportView")} ${slot + 1}`}
                  value={kind}
                  disabled={dragging || p.s.dragging || layoutChanging || iprBusy}
                  onChange={(event) => {
                    const next = event.currentTarget.value as ViewKind;
                    if (four) {
                      setActivePane(slot);
                      const updated: ViewKinds = [...quad];
                      updated[slot] = next;
                      changeViewport({ quad: updated });
                    } else changeViewport({ single: next });
                  }}
                >
                  {(Object.keys(viewportLabels) as ViewKind[]).map((mode) => (
                    <option value={mode} key={mode} disabled={mode === "camera" && !p.s.render_camera}>
                      {p.t(viewportLabels[mode])}
                    </option>
                  ))}
                </select>
              </div>
            ))}
          </div>
        )}
        {four && !ipr?.active && !comparing && <>{divider(0)}{divider(1)}</>}
        {selectingRegion && ipr?.active && ipr.size && (
          <RegionPicker size={ipr.size} label={p.t("iprRegionDrag")}
            cancel={() => setSelectingRegion(false)} commit={(region) => void setRegion(region)} />
        )}
        {!ready && (
          <div className="native-message">
            <Monitor size={42} strokeWidth={1} />
            <span>
              {p.t(
                !desktop
                  ? "browser"
                  : embeddedPlatform
                    ? "startingViewport"
                    : "platformViewport",
              )}
            </span>
            {desktop && (
              <button
                onClick={() => {
                  if (embeddedPlatform) setAttempt((v) => v + 1);
                  else void p.call("open_viewport");
                }}
              >
                {p.t(embeddedPlatform ? "retry" : "launch")}
              </button>
            )}
          </div>
        )}
        {error && (
          <div role="alert" className="viewport-error">
            {p.t("viewportError")}
            <InfoTip label={p.t("info")} text={error} />
          </div>
        )}
      </div>
    </>
  );
}
