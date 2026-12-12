import { ArrowLeftRight, Trash2 } from "lucide-react";
import { IconButton } from "./EditorChrome";
import type { Key } from "./i18n";

const variants = {
  raw: "iprBeauty",
  denoised: "historyDenoised",
  mixed: "iprComposite",
} as const;

export type HistorySlot = { id: number; variant: keyof typeof variants };
type Entry = {
  id: number;
  samples: number;
  size: [number, number];
  gains: [number, number, number, number];
};
export type RenderHistory = {
  entries: Entry[];
  comparison: [HistorySlot, HistorySlot] | null;
  bytes: number;
};
export type HistoryAction =
  | { type: "get" | "capture" | "live" }
  | { type: "show"; left: HistorySlot; right: HistorySlot }
  | { type: "remove"; id: number };

export function HistoryControls({
  history,
  busy,
  t,
  act,
}: {
  history: RenderHistory;
  busy: boolean;
  t: (key: Key) => string;
  act: (action: HistoryAction) => void;
}) {
  const comparison = history.comparison;
  if (!comparison) return null;
  const [left, right] = comparison;
  const update = (index: number, slot: HistorySlot) =>
    act({
      type: "show",
      left: index === 0 ? slot : left,
      right: index === 1 ? slot : right,
    });
  return (
    <div
      className="render-history-slots"
      role="group"
      aria-label={t("historyCompare")}
    >
      {comparison.map((slot, index) => {
        const side = index === 0 ? "A" : "B";
        const entry = history.entries.find((item) => item.id === slot.id);
        return (
          <div className="render-history-slot" key={side}>
            <strong>{side}</strong>
            <select
              aria-label={`${t("historySnapshot")} ${side}`}
              value={slot.id}
              disabled={busy}
              onChange={(event) =>
                update(index, {
                  ...slot,
                  id: Number(event.currentTarget.value),
                })
              }
            >
              {history.entries.map((item) => (
                <option key={item.id} value={item.id}>
                  #{item.id} · {item.size[0]}×{item.size[1]} · {item.samples}
                </option>
              ))}
            </select>
            <select
              aria-label={`${t("iprChannel")} ${side}`}
              value={slot.variant}
              disabled={busy}
              onChange={(event) =>
                update(index, {
                  ...slot,
                  variant: event.currentTarget.value as HistorySlot["variant"],
                })
              }
            >
              {(Object.keys(variants) as HistorySlot["variant"][]).map(
                (variant) => (
                  <option key={variant} value={variant}>
                    {t(variants[variant])}
                  </option>
                ),
              )}
            </select>
            {slot.variant === "mixed" && entry && (
              <span className="render-history-gains" title={t("lightGroup")}>
                {entry.gains
                  .map((gain, group) => `G${group + 1} × ${gain.toFixed(2)}`)
                  .join(" · ")}
              </span>
            )}
            <IconButton
              icon={Trash2}
              label={`${t("historyRemove")} #${slot.id}`}
              disabled={busy}
              onClick={() => act({ type: "remove", id: slot.id })}
            />
          </div>
        );
      })}
      <IconButton
        icon={ArrowLeftRight}
        label={t("historySwap")}
        disabled={busy}
        onClick={() => act({ type: "show", left: right, right: left })}
      />
    </div>
  );
}
