import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useState, useEffect, useRef, type ReactNode } from "react";
import {
  Grip,
  ChevronDown,
  Settings,
  Box,
  Circle,
  Square,
  Undo2,
  Redo2,
  Save,
  FolderOpen,
  Monitor,
  RotateCcw,
  FlipHorizontal2,
  Trash2,
  MousePointer2,
  Move,
  Rotate3D,
  Scaling,
  PanelLeft,
  PanelRight,
  Film,
  Maximize2,
  Minimize2,
} from "lucide-react";
import { useEditor, desktop } from "./store";
import { dictionaries, type Key } from "./i18n";
import { Scene, Inspector, Timeline, type PanelProps, type TimelineTab } from "./panels";
import { IconButton, InfoTip, Menu } from "./EditorChrome";
import { Viewport } from "./Viewport";
import { LoadProgress } from "./LoadProgress";
import { RecoveryControl } from "./RecoveryControl";
import { RenderSettings } from "./RenderSettings";
import { UsdImport } from "./UsdImport";
import { HardwareSlider } from "./HardwareSlider";
import { usePreferences } from "./preferences";
import { PreferencesWindow } from "./PreferencesWindow";
type DockEdge = "left" | "right" | "top" | "bottom";
type DockPlacement = { edge: DockEdge; size: number };
type DockLayout = Record<string, DockPlacement>;

function DockSplit({
  placement,
  panel,
  children,
  label,
  save,
  expanded = false,
}: {
  placement: DockPlacement;
  panel: ReactNode;
  children: ReactNode;
  label: string;
  save: (placement: DockPlacement) => Promise<void>;
  expanded?: boolean;
}) {
  const drag = useRef<{ pointer: number; origin: number; size: number } | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const [pending, setPending] = useState<number | null>(null);
  const saveSequence = useRef(0);
  const { edge, size } = placement;
  const horizontal = edge === "left" || edge === "right";
  const first = edge === "left" || edge === "top";
  const clamp = (value: number) =>
    Math.min(600, Math.max(72, Math.round(value)));
  const coordinate = (event: { clientX: number; clientY: number }) =>
    horizontal ? event.clientX : event.clientY;
  const next = (position: number, start: { origin: number; size: number }) =>
    clamp(start.size + (first ? 1 : -1) * (position - start.origin));
  const actualSize = (divider: HTMLElement) => {
    const bounds = divider.parentElement?.firstElementChild?.getBoundingClientRect();
    return bounds ? (horizontal ? bounds.width : bounds.height) : (pending ?? size);
  };
  const commit = async (value: number) => {
    const sequence = ++saveSequence.current;
    setPending(value);
    try {
      await save({ edge, size: value });
    } finally {
      if (sequence === saveSequence.current) setPending(null);
    }
  };
  const visibleSize = preview ?? pending ?? size;
  // Keep enough of the remaining pane visible while letting the node canvas grow.
  const limit = expanded ? "max(42%, calc(100% - 205px))" : "42%";
  return (
    <div className={`dock-split dock-split-${edge}`}>
      <div
        className="dock-pane"
        style={{ flexBasis: `min(${visibleSize}px, ${limit})` }}
      >
        {panel}
      </div>
      <div
        className="dock-divider"
        role="separator"
        aria-label={label}
        aria-orientation={horizontal ? "vertical" : "horizontal"}
        aria-valuemin={72}
        aria-valuemax={600}
        aria-valuenow={visibleSize}
        tabIndex={0}
        onPointerDown={(event) => {
          if (event.button !== 0 || drag.current) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = {
            pointer: event.pointerId,
            origin: coordinate(event),
            size: actualSize(event.currentTarget),
          };
        }}
        onPointerMove={(event) => {
          if (drag.current?.pointer === event.pointerId) {
            setPreview(next(coordinate(event), drag.current));
          }
        }}
        onPointerUp={(event) => {
          const start = drag.current;
          if (!start || start.pointer !== event.pointerId) return;
          drag.current = null;
          if (coordinate(event) !== start.origin) {
            void commit(next(coordinate(event), start));
          }
          setPreview(null);
        }}
        onLostPointerCapture={(event) => {
          if (drag.current?.pointer === event.pointerId) {
            drag.current = null;
            setPreview(null);
          }
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            drag.current = null;
            setPreview(null);
          }
          const keys = horizontal
            ? ["ArrowLeft", "ArrowRight"]
            : ["ArrowUp", "ArrowDown"];
          const index = keys.indexOf(event.key);
          if (index < 0) return;
          event.preventDefault();
          const delta = (index === 0 ? -12 : 12) * (first ? 1 : -1);
          void commit(clamp(actualSize(event.currentTarget) + delta));
        }}
      />
      <div className="dock-remainder">{children}</div>
    </div>
  );
}

function Camera({ p }: { p: PanelProps }) {
  const [camera, setCamera] = useState({
    yaw: p.s.camera[0],
    pitch: p.s.camera[1],
    distance: p.s.camera[2],
  });
  useEffect(
    () =>
      setCamera({
        yaw: p.s.camera[0],
        pitch: p.s.camera[1],
        distance: p.s.camera[2],
      }),
    [p.s.camera[0], p.s.camera[1], p.s.camera[2]],
  );
  const fields = [
    ["yaw", "orbit", 0, 6.2832],
    ["pitch", "elevation", -1.4, 1.4],
    ["distance", "distance", 1.5, 30],
  ] as const;
  return (
    <div className="camera-controls">
      {fields.map(([key, label, min, max]) => (
        <label key={key}>
          <span>{p.t(label)}</span>
          <HardwareSlider
            min={Math.min(min, camera[key])}
            max={Math.max(max, camera[key])}
            step="0.05"
            value={camera[key]}
            disabled={p.disabled}
            onChange={(e) => {
              const c = { ...camera, [key]: +e.target.value };
              setCamera(c);
            }}
            onPointerUp={() => void p.execute({ type: "camera", ...camera })}
            onKeyUp={() => void p.execute({ type: "camera", ...camera })}
          />
        </label>
      ))}
      <button
        title={p.t("reset")}
        aria-label={p.t("reset")}
        disabled={p.disabled}
        onClick={() => {
          const c = { yaw: 0.7, pitch: 0.45, distance: 7 };
          setCamera(c);
          void p.execute({ type: "camera_reset" });
        }}
      >
        <RotateCcw size={14} />
      </button>
    </div>
  );
}
export default function App() {
  const { snapshot: s, error, busy, execute, call } = useEditor();
  const preferences = usePreferences();
  const { language } = preferences;
  const [shelf, setShelf] = useState<"polygon" | "view">("polygon");
  const [hidden, setHidden] = useState<string[]>([]);
  const [focused, setFocused] = useState(false);
  const [timelineTab, setTimelineTab] = useState<TimelineTab>(() =>
    localStorage.getItem("u3d-timeline-tab") === "materials" ? "materials" : "timeline",
  );
  const t = (k: Key) => dictionaries[language][k];
  const p: PanelProps = {
    s,
    t,
    execute,
    call,
    disabled: !desktop || busy || s.dragging,
  };
  const query = new URLSearchParams(location.search);
  const standalone = query.get("panel");
  const tool = query.get("tool");
  const openPreferences = () =>
    void call("open_tool_window", { panel: "preferences", title: t("preferences") });
  const openRenderSettings = () =>
    void call("open_tool_window", { panel: "render-settings", title: t("renderSettings") });
  const timelineProps = {
    ...p, tab: timelineTab, language, openSettings: openRenderSettings,
    changeTab: (tab: TimelineTab) => {
      setTimelineTab(tab);
      localStorage.setItem("u3d-timeline-tab", tab);
    },
  };
  const [dockPreview, setDockPreview] = useState<DockEdge | null>(null);
  const [dockLayout, setDockLayout] = useState<DockLayout>({});
  const dockPointer = useRef<{
    id: number;
    x: number;
    y: number;
    moved: boolean;
  } | null>(null);
  const dockQueue = useRef(Promise.resolve());
  const dockResizeQueue = useRef(Promise.resolve());
  const dockMovePending = useRef(false);
  const sendDock = (phase: "move" | "drop" | "cancel") => {
    if (phase === "move" && dockMovePending.current) return;
    if (phase === "move") dockMovePending.current = true;
    dockQueue.current = dockQueue.current
      .then(async () => {
        try {
          await invoke("drag_dock_panel", { phase });
        } finally {
          if (phase === "move") dockMovePending.current = false;
        }
      })
      .catch(console.error);
  };
  const cancelDock = () => {
    if (dockPointer.current === null) return;
    dockPointer.current = null;
    sendDock("cancel");
  };
  useEffect(() => {
    if (standalone || tool || !desktop) return;
    let disposed = false;
    let changed = false;
    const layoutSubscription = listen<DockLayout>(
      "dock-layout-changed",
      ({ payload }) => {
        changed = true;
        if (!disposed) setDockLayout(payload);
      },
    );
    void layoutSubscription
      .then(() => invoke<DockLayout>("get_dock_layout"))
      .then((layout) => {
        if (!disposed && !changed) setDockLayout(layout);
      })
      .catch(console.error);
    const subscriptions = [
      layoutSubscription,
      listen<DockEdge | null>("panel-dock-preview", ({ payload }) =>
        setDockPreview(payload),
      ),
      listen<string>("panel-dock-complete", ({ payload }) => {
        setFocused(false);
        setHidden((current) => current.filter((panel) => panel !== payload));
      }),
    ];
    return () => {
      disposed = true;
      for (const subscription of subscriptions)
        void subscription.then((stop) => stop());
    };
  }, [standalone, tool]);
  const selected = s.document.objects.find((o) => o.id === s.document.selected);
  const toggle = (panel: string) =>
    setHidden((value) =>
      value.includes(panel)
        ? value.filter((v) => v !== panel)
        : [...value, panel],
    );
  const shown = (panel: string) =>
    !focused && !hidden.includes(panel) && !s.floating.includes(panel);
  useEffect(() => {
    if (tool) return;
    const f = (e: KeyboardEvent) => {
      if (
        e.isComposing ||
        (e.target as HTMLElement).closest(
          "input,select,textarea,[contenteditable=true]",
        )
      )
        return;
      if (e.shiftKey && e.code === "Space" && !standalone) {
        e.preventDefault();
        setFocused((v) => !v);
        return;
      }
      if (!desktop || busy) return;
      if (
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        !standalone &&
        ["q", "w", "e", "r"].includes(e.key.toLowerCase())
      ) {
        e.preventDefault();
        void execute({
          type: "set_tool",
          tool: { q: "select", w: "move", e: "rotate", r: "scale" }[
            e.key.toLowerCase()
          ],
        });
        return;
      }
      if (e.metaKey || e.ctrlKey) {
        const key = e.key.toLowerCase();
        if (key === "z") {
          e.preventDefault();
          void execute({ type: e.shiftKey ? "redo" : "undo" });
        }
        if (key === "s") {
          e.preventDefault();
          void call("save_document");
        }
        if (key === "o") {
          e.preventDefault();
          void call("open_document");
        }
      }
    };
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, [busy, execute, call, standalone, tool]);
  const primitives = [
    { icon: Box, kind: "cube", label: "cubeLabel" },
    { icon: Circle, kind: "sphere", label: "sphereLabel" },
    { icon: Square, kind: "plane", label: "planeLabel" },
  ] as const;
  const layoutControls = (
    <>
      <IconButton
        icon={PanelLeft}
        label={t("toggleScene")}
        aria-pressed={shown("scene")}
        disabled={s.floating.includes("scene")}
        onClick={() => {
          setFocused(false);
          toggle("scene");
        }}
      />
      <IconButton
        icon={PanelRight}
        label={t("toggleInspector")}
        aria-pressed={shown("inspector")}
        disabled={s.floating.includes("inspector")}
        onClick={() => {
          setFocused(false);
          toggle("inspector");
        }}
      />
      <IconButton
        icon={Film}
        label={t("toggleTimeline")}
        aria-pressed={shown("timeline")}
        disabled={s.floating.includes("timeline")}
        onClick={() => {
          setFocused(false);
          toggle("timeline");
        }}
      />
    </>
  );
  if (tool) {
    const close = () => void call("close_tool_window");
    return (
      <main className="tool-window">
        {tool === "preferences" ? (
          <PreferencesWindow {...preferences} t={t} close={close} />
        ) : tool === "render-settings" ? (
          <RenderSettings language={language} objects={s.document.objects} close={close} />
        ) : tool === "usd-import" ? (
          <UsdImport t={t} close={close} />
        ) : tool === "recovery" ? (
          <RecoveryControl t={t} close={close} />
        ) : null}
        {error && <div className="error" role="alert">{error}</div>}
      </main>
    );
  }
  if (standalone)
    return (
      <div className="standalone">
        <div className="floating-toolbar">
          <button
            type="button"
            className="dock-grip"
            title={t("dragDock")}
            aria-label={t("dragDock")}
            disabled={!desktop || busy || s.dragging}
            onPointerDown={(event) => {
              if (event.button !== 0 || dockPointer.current !== null) return;
              event.currentTarget.setPointerCapture(event.pointerId);
              dockPointer.current = {
                id: event.pointerId,
                x: event.screenX,
                y: event.screenY,
                moved: false,
              };
            }}
            onPointerMove={(event) => {
              const drag = dockPointer.current;
              if (!drag || drag.id !== event.pointerId) return;
              drag.moved ||=
                Math.hypot(event.screenX - drag.x, event.screenY - drag.y) >= 5;
              if (drag.moved) sendDock("move");
            }}
            onPointerUp={(event) => {
              const drag = dockPointer.current;
              if (!drag || drag.id !== event.pointerId) return;
              dockPointer.current = null;
              if (drag.moved) sendDock("drop");
            }}
            onPointerCancel={cancelDock}
            onLostPointerCapture={cancelDock}
            onBlur={cancelDock}
            onKeyDown={(event) => {
              if (event.key === "Escape") cancelDock();
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                void call("dock_panel", { panel: standalone });
              }
            }}
          >
            <Grip size={16} />
          </button>
          <IconButton icon={Settings} label={t("preferences")} disabled={!desktop} onClick={openPreferences} />
        </div>
        {standalone === "scene" ? (
          <Scene {...p} standalone />
        ) : standalone === "inspector" ? (
          <Inspector {...p} standalone />
        ) : (
          <Timeline {...timelineProps} standalone />
        )}
        {error && (
          <div role="alert" className="error">
            {error}
          </div>
        )}
      </div>
    );
  return (
    <div className="app" aria-busy={busy}>
      {dockPreview && (
        <div className={`dock-preview dock-preview-${dockPreview}`}>
          <span>{t("dock")}</span>
        </div>
      )}
      <header className="app-header">
        <div className="app-brand-menu">
          <Menu label={<><strong className="brand">Universal 3D</strong><ChevronDown size={12} aria-hidden="true" /></>}>
            <button disabled={!desktop} onClick={openPreferences}>
              <Settings size={15} aria-hidden="true" />
              {t("preferences")}
            </button>
          </Menu>
        </div>
        <nav aria-label={t("modeling")}>
          <Menu label={t("file")}>
            <button disabled={p.disabled} onClick={() => void call("open_tool_window", { panel: "usd-import", title: t("usdImport") })}>
              <FolderOpen size={15} />
              {t("usdImport")}
            </button>
            <button
              disabled={p.disabled}
              onClick={() => void call("open_document")}
            >
              <FolderOpen size={15} />
              {t("open")}
              <kbd>⌘/Ctrl O</kbd>
            </button>
            <button
              disabled={p.disabled}
              onClick={() => void call("save_document")}
            >
              <Save size={15} />
              {t("save")}
              <kbd>⌘/Ctrl S</kbd>
            </button>
          </Menu>
          <Menu label={t("renderSettings")}>
            <button disabled={p.disabled} onClick={openRenderSettings}>
              <Monitor size={15} />
              {t("renderSettings")}
            </button>
          </Menu>
          <Menu label={t("edit")}>
            <button
              disabled={p.disabled || !s.can_undo}
              onClick={() => void execute({ type: "undo" })}
            >
              <Undo2 size={15} />
              {t("undo")}
            </button>
            <button
              disabled={p.disabled || !s.can_redo}
              onClick={() => void execute({ type: "redo" })}
            >
              <Redo2 size={15} />
              {t("redo")}
            </button>
            <button
              disabled={p.disabled || !selected}
              onClick={() => void execute({ type: "delete" })}
            >
              <Trash2 size={15} />
              {t("delete")}
            </button>
          </Menu>
          <Menu label={t("create")}>
            {primitives.map(({ icon: Icon, kind }) => (
              <button
                key={kind}
                disabled={p.disabled}
                onClick={() => void execute({ type: "add", kind })}
              >
                <Icon size={15} />
                {t(kind)}
              </button>
            ))}
          </Menu>
          <Menu label={t("window")}>
            {(["scene", "inspector", "timeline"] as const).map((panel) => (
              <button
                key={panel}
                onClick={() => {
                  if (s.floating.includes(panel))
                    void call("float_panel", { panel });
                  else {
                    setFocused(false);
                    toggle(panel);
                  }
                }}
              >
                {t(panel)}
                <span className="menu-state">{shown(panel) ? "✓" : ""}</span>
              </button>
            ))}
            <button onClick={() => setFocused((v) => !v)}>
              {t("maximize")}
              <kbd>⇧ Space</kbd>
            </button>
            <button
              disabled={p.disabled}
              onClick={() => void call("open_viewport")}
            >
              {t("launch")}
            </button>
          </Menu>
        </nav>
      </header>
      <div className="status-line">
        <span className="menu-set">{t("modeling")}</span>
        <div className="separator" />
        <IconButton
          icon={FolderOpen}
          label={t("open")}
          disabled={p.disabled}
          onClick={() => void call("open_document")}
        />
        <IconButton
          icon={Save}
          label={t("save")}
          disabled={p.disabled}
          onClick={() => void call("save_document")}
        />
        <div className="separator" />
        <IconButton
          icon={Undo2}
          label={t("undo")}
          disabled={p.disabled || !s.can_undo}
          onClick={() => void execute({ type: "undo" })}
        />
        <IconButton
          icon={Redo2}
          label={t("redo")}
          disabled={p.disabled || !s.can_redo}
          onClick={() => void execute({ type: "redo" })}
        />
        <span className="document-title" title={s.filename}>
          {s.dirty ? "● " : ""}
          {s.filename}
        </span>
        <div className="workspace-controls">
          <label>
            <span>{t("workspace")}</span>
            <select
              aria-label={t("workspace")}
              value={focused ? "focus" : "standard"}
              onChange={(e) => {
                setFocused(e.target.value === "focus");
                if (e.target.value === "standard") setHidden([]);
              }}
            >
              <option value="standard">{t("standard")}</option>
              <option value="focus">{t("focusView")}</option>
            </select>
          </label>
          {layoutControls}
        </div>
      </div>
      <section className="shelf" aria-label={t("create")}>
        <div className="shelf-tabs">
          <button
            aria-pressed={shelf === "polygon"}
            onClick={() => setShelf("polygon")}
          >
            {t("polygon")}
          </button>
          <button
            aria-pressed={shelf === "view"}
            onClick={() => setShelf("view")}
          >
            {t("view")}
          </button>
        </div>
        <div className="shelf-tools">
          {shelf === "polygon" ? (
            <>
              {primitives.map(({ icon: Icon, kind, label }) => (
                <button
                  className="shelf-button primitive"
                  key={kind}
                  title={t(kind)}
                  aria-label={t(kind)}
                  disabled={p.disabled}
                  onClick={() => void execute({ type: "add", kind })}
                >
                  <Icon size={25} strokeWidth={1.6} />
                  <span>{t(label)}</span>
                </button>
              ))}
              <div className="separator" />
              <button
                className="shelf-button"
                aria-pressed={selected?.mirror ?? false}
                title={t("mirror")}
                disabled={p.disabled || !selected}
                onClick={() =>
                  selected &&
                  void execute({
                    type: "update",
                    object: { ...selected, mirror: !selected.mirror },
                  })
                }
              >
                <FlipHorizontal2 size={25} strokeWidth={1.6} />
                <span>{t("mirrorLabel")}</span>
              </button>
              <button
                className="shelf-button danger"
                title={t("delete")}
                disabled={p.disabled || !selected}
                onClick={() => void execute({ type: "delete" })}
              >
                <Trash2 size={23} strokeWidth={1.6} />
                <span>{t("deleteLabel")}</span>
              </button>
            </>
          ) : (
            <>
              <IconButton
                icon={Monitor}
                label={t("launch")}
                disabled={p.disabled}
                onClick={() => void call("open_viewport")}
              />
              {layoutControls}
              <IconButton
                icon={RotateCcw}
                label={t("reset")}
                disabled={p.disabled}
                onClick={() =>
                  void execute({
                    type: "camera_reset",
                  })
                }
              />
            </>
          )}
        </div>
      </section>
      {error && (
        <div className="error" role="alert">
          {error}
        </div>
      )}
      <main
        className={`workspace ${!shown("scene") ? "scene-floating" : ""} ${!shown("inspector") ? "inspector-floating" : ""}`}
      >
        <aside className="toolbox" aria-label={t("transform")}>
          <IconButton
            icon={MousePointer2}
            label={`${t("selectTool")} (Q)`}
            disabled={!desktop || busy}
            aria-pressed={s.tool === "select"}
            onClick={() => void execute({ type: "set_tool", tool: "select" })}
          />
          <IconButton
            icon={Move}
            label={`${t("moveTool")} (W)`}
            disabled={!desktop || busy}
            aria-pressed={s.tool === "move"}
            onClick={() => void execute({ type: "set_tool", tool: "move" })}
          />
          <IconButton
            icon={Rotate3D}
            label={`${t("rotateTool")} (E)`}
            disabled={!desktop || busy}
            aria-pressed={s.tool === "rotate"}
            onClick={() => void execute({ type: "set_tool", tool: "rotate" })}
          />
          <IconButton
            icon={Scaling}
            label={`${t("scaleTool")} (R)`}
            disabled={!desktop || busy}
            aria-pressed={s.tool === "scale"}
            onClick={() => void execute({ type: "set_tool", tool: "scale" })}
          />
          <div className="separator" />
          <IconButton
            icon={focused ? Minimize2 : Maximize2}
            label={t("maximize")}
            aria-pressed={focused}
            onClick={() => setFocused((v) => !v)}
          />
        </aside>
        <div className="dock-area">
          {(
            [
              ["inspector", { edge: "right", size: 256 }, <Inspector {...p} />],
              ["scene", { edge: "left", size: 210 }, <Scene {...p} />],
              ["timeline", { edge: "bottom", size: 118 }, <Timeline {...timelineProps} />],
            ] as [string, DockPlacement, ReactNode][]
          ).reduce<ReactNode>(
            (center, [panel, fallback, content]) => {
              const graphVisible = panel === "timeline" && timelineTab === "materials";
              const placement = dockLayout[panel] ?? (graphVisible ? { ...fallback, size: 280 } : fallback);
              return shown(panel) ? (
                <DockSplit
                  key={panel}
                  placement={placement}
                  expanded={graphVisible}
                  panel={content}
                  label={t("resizeSplit")}
                  save={(placement) => {
                    if (!desktop) {
                      setDockLayout((layout) => ({ ...layout, [panel]: placement }));
                      return Promise.resolve();
                    }
                    const commit = dockResizeQueue.current.then(async () => {
                      await call("set_dock_placement", { panel, placement });
                      try {
                        setDockLayout(await invoke<DockLayout>("get_dock_layout"));
                      } catch (failure) {
                        console.error(failure);
                      }
                    });
                    dockResizeQueue.current = commit;
                    return commit;
                  }}
                >
                  {center}
                </DockSplit>
              ) : center;
            },
            <section className="panel viewport">
              <header className="panel-heading">
                <h2>{t("viewport")}</h2>
                <span className="muted">{t("perspective")}</span>
                <IconButton
                  icon={focused ? Minimize2 : Maximize2}
                  label={t("maximize")}
                  onClick={() => setFocused((v) => !v)}
                />
              </header>
              <Viewport p={p} />
              <Camera p={p} />
            </section>,
          )}
        </div>
      </main>
      <footer className="statusbar">
        <LoadProgress t={t} />
        <span>
          {t(busy ? "busy" : desktop ? "ready" : "preview")}
          <RecoveryControl t={t} />
          {!desktop && <InfoTip label={t("info")} text={t("browser")} />}
        </span>
        <span>
          {s.document.objects.length} {t("objects")}
          <span className="status-version">Universal 3D · 0.1.0</span>
        </span>
      </footer>
    </div>
  );
}
