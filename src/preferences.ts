import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Language } from "./i18n";
import { desktop } from "./store";

export type Appearance = "system" | "light" | "dark";
type Preferences = { language: Language | null; appearance: Appearance };
export type PreferenceEdit =
  | { type: "language"; value: Language }
  | { type: "appearance"; value: Appearance };

const languageKey = "u3d-language";
const appearanceKey = "u3d-appearance";

function localPreferences(): Preferences {
  const language = localStorage.getItem(languageKey);
  const appearance = localStorage.getItem(appearanceKey);
  return {
    language: language === "en" || language === "zh" ? language : "ja",
    appearance:
      appearance === "system" || appearance === "light" ? appearance : "dark",
  };
}

export function usePreferences() {
  const [preferences, setPreferences] = useState(localPreferences);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);
  const language = preferences.language ?? "ja";

  useEffect(() => {
    if (!desktop) {
      const update = (event: StorageEvent) => {
        if (
          !event.key ||
          event.key === languageKey ||
          event.key === appearanceKey
        )
          setPreferences(localPreferences());
      };
      window.addEventListener("storage", update);
      return () => window.removeEventListener("storage", update);
    }
    let disposed = false;
    const accept = (settings: Preferences) => {
      setPreferences((current) => ({
        ...settings,
        language: settings.language ?? current.language,
      }));
    };
    const subscription = listen<Preferences>(
      "preferences-changed",
      ({ payload }) => {
        if (disposed) return;
        generation.current++;
        accept(payload);
      },
    );
    void subscription
      .then(async () => {
        const version = generation.current;
        const settings = await invoke<Preferences>("get_preferences");
        if (!disposed && version === generation.current) accept(settings);
      })
      .catch((failure) => {
        if (!disposed) setError(String(failure));
      });
    return () => {
      disposed = true;
      void subscription.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  useLayoutEffect(() => {
    document.documentElement.lang = language === "zh" ? "zh-CN" : language;
    localStorage.setItem(languageKey, language);
  }, [language]);

  useLayoutEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      document.documentElement.dataset.theme =
        preferences.appearance === "system"
          ? media.matches
            ? "dark"
            : "light"
          : preferences.appearance;
    };
    apply();
    if (preferences.appearance !== "system") return;
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [preferences.appearance]);

  async function change(edit: PreferenceEdit) {
    if (!desktop) {
      localStorage.setItem(
        edit.type === "language" ? languageKey : appearanceKey,
        edit.value,
      );
      setPreferences(localPreferences());
      return;
    }
    if (pending) return;
    setPending(true);
    setError("");
    const version = generation.current;
    try {
      const settings = await invoke<Preferences>("set_preference", { edit });
      if (generation.current === version) {
        setPreferences((current) => ({
          ...settings,
          language: settings.language ?? current.language,
        }));
      }
    } catch (failure) {
      setError(String(failure));
    } finally {
      setPending(false);
    }
  }

  return {
    language,
    appearance: preferences.appearance,
    pending,
    error,
    change,
  };
}
