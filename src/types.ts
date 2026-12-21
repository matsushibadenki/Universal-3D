export type Modifier = { channel: "mirror" | "visibility" | "subdivision"; value: boolean; enabled: boolean; source_id?: number };
export type SceneObject = {
  id: number;
  name: string;
  kind: string;
  mesh_id?: string;
  position: number[];
  rotation: number[];
  scale: number[];
  shear: number[];
  visible: boolean;
  mirror: boolean;
  modifiers?: Modifier[];
};
export type OutlinerItem = { kind: "object" | "folder"; id: number };
export type OutlinerEntry = {
  item: OutlinerItem;
  parent: number | null;
  name?: string;
  hidden?: boolean;
};
export type Snapshot = {
  revision: number;
  render_configuration_revision: number;
  document: {
    version: number;
    objects: SceneObject[];
    selected: number | null;
    outliner?: OutlinerEntry[];
  };
  can_undo: boolean;
  can_redo: boolean;
  dirty: boolean;
  filename: string;
  floating: string[];
  viewport: boolean;
  render_camera: boolean;
  frame: number;
  camera: number[];
  tool: "select" | "move" | "rotate" | "scale";
  transform_settings: {
    move_space: "world" | "local";
    rotate_space: "world" | "local";
    scale_space: "world" | "local";
    snap: boolean;
    move_snap: "relative" | "grid" | "vertex" | "edge" | "face";
    move_step: number;
    rotate_step: number;
    scale_step: number;
  };
  dragging: boolean;
};
export type Command = { type: string; [key: string]: unknown };
export const preview: Snapshot = {
  revision: 0,
  render_configuration_revision: 0,
  document: {
    version: 2,
    objects: [
      {
        id: 1,
        name: "Cube",
        kind: "cube",
        position: [0, 0, 0],
        rotation: [0, 0, 0],
        scale: [1, 1, 1],
        shear: [0, 0, 0],
        visible: true,
        mirror: false,
      },
    ],
    selected: 1,
  },
  can_undo: false,
  can_redo: false,
  dirty: false,
  filename: "Untitled.u3d",
  floating: [],
  viewport: false,
  render_camera: false,
  frame: 1,
  camera: [0.7, 0.45, 7],
  tool: "select",
  transform_settings: {
    move_space: "world",
    rotate_space: "local",
    scale_space: "local",
    snap: false,
    move_snap: "relative",
    move_step: 1,
    rotate_step: 15,
    scale_step: 0.1,
  },
  dragging: false,
};

export type EditorChange = Omit<Snapshot, "document"> & {
  base_revision: number;
  patches: { start: number; remove: number; objects: SceneObject[] }[];
  reset: Snapshot["document"] | null;
  outliner?: OutlinerEntry[];
  selected: number | null;
};
