import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  Box,
  Check,
  ChevronDown,
  ChevronRight,
  Circle,
  Eye,
  EyeOff,
  Folder,
  FolderOpen,
  FolderPlus,
  Pencil,
  Search,
  Square,
  Ungroup,
  X,
} from "lucide-react";
import { IconButton } from "./EditorChrome";
import type { PanelProps } from "./panels";
import type { OutlinerEntry, OutlinerItem, SceneObject } from "./types";

type Destination =
  | { position: "before" | "after"; anchor: OutlinerItem }
  | { position: "inside"; folder: number }
  | { position: "root" };
type Edit =
  | { action: "create"; name: string }
  | { action: "rename"; id: number; name: string }
  | { action: "set_hidden"; id: number; hidden: boolean }
  | { action: "dissolve"; id: number }
  | { action: "move"; item: OutlinerItem; target: Destination };

type Drag = {
  pointer: number;
  handle: HTMLButtonElement;
  item: OutlinerItem;
  revision: number;
  start: [number, number];
  moving: boolean;
};
type Row = OutlinerEntry & {
  title: string;
  object?: SceneObject;
  depth: number;
  folderHidden: boolean;
};
type NameEditor = { id?: number; name: string };
const keyOf = ({ kind, id }: OutlinerItem) => `${kind}-${id}`;
const icons: Record<string, typeof Box> = {
  cube: Box,
  sphere: Circle,
  plane: Square,
};

function outline(
  sceneObjects: SceneObject[],
  entries: OutlinerEntry[] | undefined,
  query: string,
  closed: Set<number>,
) {
  const objects = new Map(sceneObjects.map((object) => [object.id, object]));
  const indexed = new Map<string, OutlinerEntry>();
  const children = new Map<number | null, OutlinerEntry[]>();
  const append = (entry: OutlinerEntry) => {
    indexed.set(keyOf(entry.item), entry);
    const siblings = children.get(entry.parent);
    if (siblings) siblings.push(entry);
    else children.set(entry.parent, [entry]);
  };
  entries?.forEach(append);
  for (const object of sceneObjects) {
    const item = { kind: "object" as const, id: object.id };
    if (!indexed.has(keyOf(item))) append({ item, parent: null });
  }

  const needle = query.trim().toLocaleLowerCase();
  const name = (entry: OutlinerEntry) =>
    entry.item.kind === "folder"
      ? (entry.name ?? "")
      : (objects.get(entry.item.id)?.name ?? "");
  const matches = new Set<string>();
  if (needle) {
    const visit = (entry: OutlinerEntry, ancestorMatches: boolean): boolean => {
      const ownMatch =
        ancestorMatches || name(entry).toLocaleLowerCase().includes(needle);
      let visible = ownMatch;
      if (entry.item.kind === "folder") {
        for (const child of children.get(entry.item.id) ?? []) {
          if (visit(child, ownMatch)) visible = true;
        }
      }
      if (visible) matches.add(keyOf(entry.item));
      return visible;
    };
    for (const entry of children.get(null) ?? []) visit(entry, false);
  }
  const rows: Row[] = [];
  const flatten = (
    parent: number | null,
    depth: number,
    parentHidden: boolean,
  ) => {
    for (const entry of children.get(parent) ?? []) {
      if (needle && !matches.has(keyOf(entry.item))) continue;
      const folderHidden = parentHidden || !!entry.hidden;
      rows.push({
        ...entry,
        folderHidden,
        title: name(entry),
        depth,
        object:
          entry.item.kind === "object" ? objects.get(entry.item.id) : undefined,
      });
      if (
        entry.item.kind === "folder" &&
        (needle || !closed.has(entry.item.id))
      ) {
        flatten(entry.item.id, depth + 1, folderHidden);
      }
    }
  };
  flatten(null, 0, false);
  const count = needle
    ? rows.filter((row) => row.item.kind === "object").length
    : objects.size;
  return { rows, indexed, count };
}

function allowed(
  item: OutlinerItem,
  target: Destination,
  index: Map<string, OutlinerEntry>,
): boolean {
  if (target.position === "root") return true;
  if (target.position !== "inside" && keyOf(item) === keyOf(target.anchor))
    return false;
  if (item.kind === "object") return true;
  let parent =
    target.position === "inside"
      ? target.folder
      : index.get(keyOf(target.anchor))?.parent;
  while (parent != null) {
    if (item.id === parent) return false;
    parent = index.get(keyOf({ kind: "folder", id: parent }))?.parent;
  }
  return true;
}

export function Outliner({ p }: { p: PanelProps }) {
  const [query, setQuery] = useState("");
  const [closed, setClosed] = useState<Set<number>>(() => new Set());
  const [naming, setNaming] = useState<NameEditor | null>(null);
  const [moving, setMoving] = useState(false);
  const [drop, setDrop] = useState<Destination | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const suppressClick = useRef<string | null>(null);
  const { objects, outliner } = p.s.document;
  const layout = useMemo(
    () => outline(objects, outliner, query, closed),
    [objects, outliner, query, closed],
  );
  const edit = (edit: Edit, revision = p.s.revision) =>
    p.execute({ type: "edit_outliner", edit, editBaseRevision: revision });

  function cancel() {
    const session = drag.current;
    drag.current = null;
    if (session?.handle.hasPointerCapture(session.pointer))
      session.handle.releasePointerCapture(session.pointer);
    setDrop(null);
    setMoving(false);
  }

  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !drag.current) return;
      if (drag.current.moving) suppressClick.current = keyOf(drag.current.item);
      cancel();
      event.preventDefault();
      event.stopPropagation();
    };
    const blur = () => {
      if (drag.current) cancel();
    };
    window.addEventListener("keydown", escape, true);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("blur", blur);
    };
  }, []);

  function expand(id: number, open: boolean) {
    setClosed((previous) => {
      const next = new Set(previous);
      if (open) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function destination(event: ReactPointerEvent): Destination | null {
    const area = list.current;
    const hit = document.elementFromPoint(event.clientX, event.clientY);
    if (!area || !area.contains(hit)) return null;
    const row = hit?.closest<HTMLElement>("[data-outliner-row]");
    const entry = row
      ? layout.indexed.get(row.dataset.outlinerRow ?? "")
      : undefined;
    if (!entry || !row) return { position: "root" };
    const bounds = row.getBoundingClientRect();
    const fraction = (event.clientY - bounds.top) / bounds.height;
    if (entry.item.kind === "folder" && fraction >= 0.25 && fraction <= 0.75) {
      return { position: "inside", folder: entry.item.id };
    }
    return {
      position: fraction < 0.5 ? "before" : "after",
      anchor: entry.item,
    };
  }

  function start(
    event: ReactPointerEvent<HTMLButtonElement>,
    item: OutlinerItem,
  ) {
    if (p.disabled || event.button !== 0 || !event.isPrimary || drag.current)
      return;
    suppressClick.current = null;
    drag.current = {
      pointer: event.pointerId,
      handle: event.currentTarget,
      item,
      revision: p.s.revision,
      start: [event.clientX, event.clientY],
      moving: false,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function move(event: ReactPointerEvent) {
    const session = drag.current;
    if (!session || session.pointer !== event.pointerId) return;
    if (
      !session.moving &&
      Math.hypot(
        event.clientX - session.start[0],
        event.clientY - session.start[1],
      ) < 4
    )
      return;
    if (!session.moving) {
      session.moving = true;
      setMoving(true);
    }
    const area = list.current;
    if (area) {
      const bounds = area.getBoundingClientRect();
      if (event.clientX >= bounds.left && event.clientX <= bounds.right) {
        if (event.clientY < bounds.top + 16) area.scrollTop -= 10;
        if (event.clientY > bounds.bottom - 16) area.scrollTop += 10;
      }
    }
    const target = destination(event);
    setDrop(
      target && allowed(session.item, target, layout.indexed) ? target : null,
    );
  }

  function end(event: ReactPointerEvent) {
    const session = drag.current;
    if (!session || session.pointer !== event.pointerId) return;
    const target = session.moving ? destination(event) : null;
    cancel();
    if (session.moving) suppressClick.current = keyOf(session.item);
    if (p.disabled || !target || !allowed(session.item, target, layout.indexed))
      return;
    if (target.position === "inside") expand(target.folder, true);
    void edit({ action: "move", item: session.item, target }, session.revision);
  }

  function clickRow(row: Row) {
    const key = keyOf(row.item);
    if (suppressClick.current === key) {
      suppressClick.current = null;
      return;
    }
    if (row.item.kind === "folder")
      expand(row.item.id, closed.has(row.item.id));
    else void p.execute({ type: "select", id: row.item.id });
  }

  return (
    <>
      <div className="outliner-tools">
        <label className="scene-search">
          <Search size={14} />
          <input
            type="search"
            placeholder={p.t("search")}
            aria-label={p.t("search")}
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
          />
        </label>
        <IconButton
          icon={FolderPlus}
          label={p.t("outlinerNewFolder")}
          disabled={p.disabled}
          onClick={() => setNaming({ name: p.t("outlinerNewFolder") })}
        />
      </div>
      {naming && (
        <form
          className="outliner-name"
          onSubmit={(event) => {
            event.preventDefault();
            const name = naming.name.trim();
            if (!name || p.disabled) return;
            void edit(
              naming.id === undefined
                ? { action: "create", name }
                : { action: "rename", id: naming.id, name },
            );
            if (naming.id === undefined) setQuery("");
            setNaming(null);
          }}
        >
          <input
            autoFocus
            maxLength={128}
            required
            aria-label={p.t("outlinerFolderName")}
            value={naming.name}
            onFocus={(event) => event.currentTarget.select()}
            onChange={(event) =>
              setNaming({ ...naming, name: event.currentTarget.value })
            }
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                setNaming(null);
              }
            }}
          />
          <button
            type="submit"
            className="icon-button"
            aria-label={p.t("outlinerConfirm")}
            disabled={p.disabled || !naming.name.trim()}
          >
            <Check size={14} />
          </button>
          <IconButton
            icon={X}
            label={p.t("usdCancel")}
            onClick={() => setNaming(null)}
          />
        </form>
      )}
      <div
        className="scene-list outliner-list"
        ref={list}
        data-moving={moving || undefined}
        onPointerMove={move}
        onPointerUp={end}
        onPointerCancel={(event) => {
          if (drag.current?.pointer === event.pointerId) cancel();
        }}
        onLostPointerCapture={(event) => {
          if (drag.current?.pointer === event.pointerId) cancel();
        }}
      >
        {layout.rows.map((row) => {
          const { item, object, title } = row;
          const key = keyOf(item);
          const folder = item.kind === "folder";
          const expanded = folder && (!!query.trim() || !closed.has(item.id));
          const Icon = folder
            ? expanded
              ? FolderOpen
              : Folder
            : (icons[object?.kind ?? ""] ?? Box);
          const Branch = expanded ? ChevronDown : ChevronRight;
          const edge =
            drop?.position === "inside" && folder && drop.folder === item.id
              ? "inside"
              : drop &&
                  (drop.position === "before" || drop.position === "after") &&
                  keyOf(drop.anchor) === key
                ? drop.position
                : undefined;
          const selected = object?.id === p.s.document.selected;
          return (
            <div
              key={key}
              className={`scene-row outliner-row${selected ? " selected" : ""}`}
              data-outliner-row={key}
              data-drop-edge={edge}
              data-folder-hidden={row.folderHidden || undefined}
              style={{ paddingInlineStart: 4 + Math.min(row.depth, 8) * 12 }}
            >
              <button
                type="button"
                className="outliner-item"
                aria-pressed={folder ? undefined : selected}
                aria-expanded={folder ? expanded : undefined}
                disabled={!folder && p.disabled}
                title={title}
                onPointerDown={(event) => start(event, item)}
                onClick={() => clickRow(row)}
              >
                {folder ? (
                  <Branch size={11} className="row-branch" aria-hidden="true" />
                ) : (
                  <span className="outliner-branch-spacer" />
                )}
                <Icon size={15} aria-hidden="true" />
                <span>{title}</span>
              </button>
              {folder ? (
                <>
                  <div className="outliner-folder-actions">
                    <IconButton
                      icon={Pencil}
                      label={p.t("outlinerRename")}
                      disabled={p.disabled}
                      onClick={() => setNaming({ id: item.id, name: title })}
                    />
                    <IconButton
                      icon={Ungroup}
                      label={p.t("outlinerDissolve")}
                      disabled={p.disabled}
                      onClick={() => {
                        expand(item.id, true);
                        void edit({ action: "dissolve", id: item.id });
                      }}
                    />
                  </div>
                  <IconButton
                    icon={row.hidden ? EyeOff : Eye}
                    aria-pressed={!row.hidden}
                    label={`${p.t("outlinerFolderVisibility")}: ${title}`}
                    disabled={p.disabled}
                    onClick={() =>
                      void edit({
                        action: "set_hidden",
                        id: item.id,
                        hidden: !row.hidden,
                      })
                    }
                  />
                </>
              ) : (
                object && (
                  <IconButton
                    icon={object.visible ? Eye : EyeOff}
                    disabled={p.disabled}
                    label={`${p.t("visible")}: ${title}`}
                    onClick={() =>
                      void p.execute({
                        type: "update",
                        object: { ...object, visible: !object.visible },
                      })
                    }
                  />
                )
              )}
            </div>
          );
        })}
        {!layout.rows.length && (
          <p className="muted inset">
            {p.t(query ? "noResults" : "noObjects")}
          </p>
        )}
        <div
          className="outliner-root-drop"
          data-drop-edge={drop?.position === "root" ? "inside" : undefined}
        >
          {p.t("outlinerRoot")}
        </div>
      </div>
      <div className="panel-foot">
        {layout.count} / {p.s.document.objects.length} {p.t("objects")}
      </div>
    </>
  );
}
