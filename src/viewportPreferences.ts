import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { desktop } from "./store";

export const viewportLabels = {
  perspective: "perspective",
  top: "viewportTop",
  front: "viewportFront",
  side: "viewportSide",
  camera: "viewportCamera",
} as const;

export type ViewKind = keyof typeof viewportLabels;
export type ViewSplit = [number, number];
export type ViewKinds = [ViewKind, ViewKind, ViewKind, ViewKind];

type ViewPreferences = {
  four: boolean;
  quad: ViewKinds;
  single: ViewKind;
  split: ViewSplit;
};

const key = "u3d-viewport-views";
const legacySplitKey = "u3d-viewport-split";
export const defaultSplit: ViewSplit = [0.5, 0.5];
export const clampSplit = (value: number) =>
  Math.min(0.85, Math.max(0.15, value));
const defaults: ViewPreferences = {
  four: false,
  quad: ["top", "perspective", "front", "side"],
  single: "perspective",
  split: defaultSplit,
};

function parseSplit(value: unknown): ViewSplit | undefined {
  if (
    Array.isArray(value) &&
    value.length === 2 &&
    value.every(Number.isFinite)
  ) {
    return [clampSplit(value[0]), clampSplit(value[1])];
  }
}

function parseKind(value: unknown): value is ViewKind {
  return typeof value === "string" && Object.hasOwn(viewportLabels, value);
}

function readLocal(): ViewPreferences {
  try {
    const saved: Partial<ViewPreferences> | null = JSON.parse(
      localStorage.getItem(key) ?? "null",
    );
    const legacy: unknown = JSON.parse(
      localStorage.getItem(legacySplitKey) ?? "null",
    );
    const quad = saved?.quad;
    return {
      four: saved?.four === true,
      quad:
        Array.isArray(quad) && quad.length === 4 && quad.every(parseKind)
          ? quad
          : defaults.quad,
      single: parseKind(saved?.single) ? saved.single : defaults.single,
      split: parseSplit(saved?.split) ?? parseSplit(legacy) ?? defaultSplit,
    };
  } catch {
    return defaults;
  }
}

let saveQueue = Promise.resolve();

function remember(value: ViewPreferences) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // The desktop preferences file remains available if the WebView cache is disabled.
  }
}

export function useViewportPreferences() {
  const [preferences, setPreferences] = useState(readLocal);
  const [saveError, setSaveError] = useState("");
  const latest = useRef(preferences);
  const editCount = useRef(0);

  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    const count = editCount.current;
    void saveQueue
      .then(async () => {
        const { viewport } = await invoke<{ viewport?: ViewPreferences }>(
          "get_preferences",
        );
        if (cancelled || !viewport || editCount.current !== count) return;
        latest.current = viewport;
        setPreferences(viewport);
        remember(viewport);
      })
      .catch((failure) => {
        if (!cancelled && editCount.current === count)
          setSaveError(String(failure));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  function change(update: Partial<ViewPreferences>) {
    const next = { ...latest.current, ...update };
    const count = ++editCount.current;
    latest.current = next;
    setPreferences(next);
    remember(next);
    if (!desktop) return;
    saveQueue = saveQueue.then(async () => {
      try {
        await invoke("set_preference", {
          edit: { type: "viewport", value: next },
        });
        if (editCount.current === count) setSaveError("");
      } catch (failure) {
        if (editCount.current === count) setSaveError(String(failure));
      }
    });
  }

  return { preferences, change, saveError };
}
