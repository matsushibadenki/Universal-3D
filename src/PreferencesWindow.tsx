import { useId, useState } from "react";
import { Globe2, Monitor, Moon, Palette, Sun } from "lucide-react";
import type { Key, Language } from "./i18n";
import type { Appearance, PreferenceEdit } from "./preferences";

const languages: { value: Language; name: string; lang: string }[] = [
  { value: "en", name: "English", lang: "en" },
  { value: "ja", name: "日本語", lang: "ja" },
  { value: "zh", name: "简体中文", lang: "zh-CN" },
];

const appearances = [
  { value: "system", label: "appearanceSystem", icon: Monitor },
  { value: "light", label: "appearanceLight", icon: Sun },
  { value: "dark", label: "appearanceDark", icon: Moon },
] as const;

export function PreferencesWindow({
  t,
  language,
  appearance,
  pending,
  error,
  change,
  close,
}: {
  t: (key: Key) => string;
  language: Language;
  appearance: Appearance;
  pending: boolean;
  error: string;
  change: (edit: PreferenceEdit) => void;
  close: () => void;
}) {
  const [tab, setTab] = useState<"language" | "appearance">("language");
  const id = useId();
  const tabs = [
    { value: "language", label: "languageSettings", icon: Globe2 },
    { value: "appearance", label: "appearanceSettings", icon: Palette },
  ] as const;
  return (
    <div
      className="preferences-window"
      onKeyDown={(event) => {
        if (event.key === "Escape" && !pending) {
          event.preventDefault();
          close();
        }
      }}
    >
      <nav
        className="preferences-tabs"
        role="tablist"
        aria-label={t("preferences")}
        aria-orientation="vertical"
        onKeyDown={(event) => {
          const next =
            event.key === "Home"
              ? "language"
              : event.key === "End"
                ? "appearance"
                : event.key === "ArrowUp" || event.key === "ArrowDown"
                  ? tab === "language"
                    ? "appearance"
                    : "language"
                  : null;
          if (!next) return;
          event.preventDefault();
          setTab(next);
          document.getElementById(`${id}-${next}`)?.focus();
        }}
      >
        {tabs.map(({ value, label, icon: Icon }) => (
          <button
            key={value}
            type="button"
            role="tab"
            id={`${id}-${value}`}
            aria-selected={tab === value}
            aria-controls={`${id}-${value}-panel`}
            tabIndex={tab === value ? 0 : -1}
            onClick={() => setTab(value)}
          >
            <Icon size={15} aria-hidden="true" />
            <span>{t(label)}</span>
          </button>
        ))}
      </nav>
      <div className="preferences-content">
        <section
          role="tabpanel"
          id={`${id}-language-panel`}
          aria-labelledby={`${id}-language`}
          hidden={tab !== "language"}
        >
          <fieldset className="preferences-options" disabled={pending}>
            <legend>{t("languageSettings")}</legend>
            {languages.map((option) => (
              <label key={option.value}>
                <input
                  type="radio"
                  name="language"
                  checked={language === option.value}
                  onChange={() =>
                    change({ type: "language", value: option.value })
                  }
                />
                <span lang={option.lang}>{option.name}</span>
              </label>
            ))}
          </fieldset>
        </section>
        <section
          role="tabpanel"
          id={`${id}-appearance-panel`}
          aria-labelledby={`${id}-appearance`}
          hidden={tab !== "appearance"}
        >
          <fieldset className="preferences-options" disabled={pending}>
            <legend>{t("appearanceSettings")}</legend>
            {appearances.map(({ value, label, icon: Icon }) => (
              <label key={value}>
                <input
                  type="radio"
                  name="appearance"
                  checked={appearance === value}
                  onChange={() => change({ type: "appearance", value })}
                />
                <Icon size={14} aria-hidden="true" />
                <span>{t(label)}</span>
              </label>
            ))}
          </fieldset>
        </section>
        {error && (
          <p className="usd-error" role="alert">
            {error}
          </p>
        )}
      </div>
    </div>
  );
}
