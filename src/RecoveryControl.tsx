import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { History, ShieldCheck, TriangleAlert, Trash2 } from "lucide-react";
import { InfoTip } from "./EditorChrome";
import { desktop } from "./store";
import { LoadProgress, cancelCurrentLoad } from "./LoadProgress";
import type { Key } from "./i18n";

type RecoveryState = {
  candidates: {
    id: string;
    filename: string;
    saved_at: number;
    bytes: number;
  }[];
  saved_at: number | null;
  error: string | null;
  scanning: boolean;
  history_bytes: number;
  history_limit_bytes: number;
};
export function RecoveryControl({
  t,
  close,
}: {
  t: (key: Key) => string;
  close?: () => void;
}) {
  const [state, setState] = useState<RecoveryState>({
    candidates: [],
    saved_at: null,
    error: null,
    scanning: true,
    history_bytes: 0,
    history_limit_bytes: 0,
  });
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const mutation = useRef(0);
  const [error, setError] = useState("");
  const initialized = useRef(false);
  const title = useRef(t("recoveryTitle"));
  title.current = t("recoveryTitle");
  const standalone = !!close;
  function openWindow() {
    return invoke("open_tool_window", {
      panel: "recovery",
      title: title.current,
    });
  }
  useEffect(() => {
    if (!desktop) return;
    let disposed = false;
    let pending = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh() {
      if (pending) return;
      pending = true;
      let scanning = false;
      try {
        const generation = mutation.current;
        const next = await invoke<RecoveryState>("get_recovery_state");
        if (disposed || generation !== mutation.current) return;
        setState(next);
        scanning = !!next.scanning;
        if (!initialized.current && !scanning) {
          initialized.current = true;
          if (next.candidates.length) {
            if (standalone) setSelected(next.candidates[0].id);
            else
              void openWindow().catch((failure) => {
                if (!disposed)
                  setState((previous) => ({
                    ...previous,
                    error: String(failure),
                  }));
              });
          }
        }
      } catch (e) {
        if (!disposed)
          setState((previous) => ({ ...previous, error: String(e) }));
      } finally {
        pending = false;
        if (!disposed)
          timer = setTimeout(() => void refresh(), scanning ? 250 : 5000);
      }
    }
    void refresh();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [standalone]);
  async function restore() {
    setBusy(true);
    setError("");
    try {
      await invoke("restore_recovery", { id: selected });
      setState(await invoke<RecoveryState>("get_recovery_state"));
      close?.();
    } catch (e) {
      setError(
        String(e).includes("LOAD_CANCELLED") ||
          String(e).includes("USD_IMPORT_CANCELLED")
          ? t("loadCancelled")
          : String(e),
      );
    } finally {
      setBusy(false);
    }
  }
  async function remove() {
    setBusy(true);
    setError("");
    mutation.current++;
    try {
      const next = await invoke<RecoveryState>("delete_recovery", {
        id: selected,
      });
      mutation.current++;
      setState(next);
      setSelected(next.candidates[0]?.id ?? "");
      setConfirmDelete(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  if (!desktop) return null;
  const mib = (bytes: number) =>
    new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(
      bytes / 1048576,
    );
  const status = state.error
    ? t("recoveryFailed")
    : state.scanning
      ? t("recoveryScanning")
      : state.saved_at
        ? `${t("recoverySaved")} · ${new Date(state.saved_at * 1000).toLocaleTimeString()}`
        : t("recoveryWaiting");
  const candidate = state.candidates.find((item) => item.id === selected);
  const Icon = state.error
    ? TriangleAlert
    : state.scanning || state.candidates.length
      ? History
      : ShieldCheck;
  if (!standalone) {
    return (
      <button
        className={`recovery-status${state.error ? " has-error" : ""}`}
        title={status}
        aria-label={status}
        aria-busy={state.scanning}
        onClick={() => {
          initialized.current = true;
          void openWindow().catch((failure) =>
            setState((previous) => ({ ...previous, error: String(failure) })),
          );
        }}
      >
        <Icon size={14} />
        {state.candidates.length > 0 && <span>{state.candidates.length}</span>}
      </button>
    );
  }
  return (
    <section
      className="usd-dialog recovery-dialog"
      aria-labelledby="recovery-title"
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        if (confirmDelete && !busy) setConfirmDelete(false);
        else if (!busy) close?.();
        else
          void cancelCurrentLoad("recovery").catch((e) => setError(String(e)));
      }}
    >
      <header>
        <strong id="recovery-title">{t("recoveryTitle")}</strong>
        <InfoTip label={t("info")} text={t("recoveryHelp")} />
      </header>
      <div className="recovery-body">
        {!state.scanning && state.history_limit_bytes > 0 && (
          <p>
            {t("recoveryStorage")} · {mib(state.history_bytes)} /{" "}
            {mib(state.history_limit_bytes)} MiB
          </p>
        )}
        {state.candidates.length > 0 ? (
          <>
            <label htmlFor="recovery-file">{t("recoveryFile")}</label>
            <select
              id="recovery-file"
              value={selected}
              disabled={busy}
              onChange={(e) => {
                setSelected(e.target.value);
                setConfirmDelete(false);
              }}
            >
              {state.candidates.map((candidate) => (
                <option key={candidate.id} value={candidate.id}>
                  {candidate.filename} ·{" "}
                  {new Date(candidate.saved_at * 1000).toLocaleString()}
                </option>
              ))}
            </select>
            {candidate && (
              <time
                dateTime={new Date(candidate.saved_at * 1000).toISOString()}
              >
                {new Date(candidate.saved_at * 1000).toLocaleString()} ·{" "}
                {mib(candidate.bytes)} MiB
              </time>
            )}
            <p>{t("recoveryCopy")}</p>
          </>
        ) : (
          <p>{status}</p>
        )}
        {busy && <LoadProgress t={t} kind="recovery" />}
        {(error || state.error) && (
          <p className="usd-error" role="alert">
            {error || state.error}
          </p>
        )}
        {confirmDelete && candidate && (
          <p role="status">
            {t("recoveryDeleteConfirm")} · {candidate.filename}
          </p>
        )}
        <div className="usd-actions">
          {candidate && (
            <button
              type="button"
              disabled={busy}
              title={t("recoveryDelete")}
              aria-label={t("recoveryDelete")}
              onClick={() =>
                confirmDelete ? void remove() : setConfirmDelete(true)
              }
            >
              {confirmDelete ? t("recoveryDelete") : <Trash2 size={14} />}
            </button>
          )}
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              if (confirmDelete) {
                setConfirmDelete(false);
                return;
              }
              initialized.current = true;
              close?.();
            }}
          >
            {t(confirmDelete ? "usdCancel" : "recoveryLater")}
          </button>
          {state.candidates.length > 0 && (
            <button
              type="button"
              disabled={busy || !candidate || confirmDelete}
              onClick={() => void restore()}
            >
              {t(busy ? "busy" : "recoveryRestore")}
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
