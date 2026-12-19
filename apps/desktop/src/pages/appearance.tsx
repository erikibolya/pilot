import { useEffect, useRef, useState } from "react";
import {
  Check,
  Layers,
  Monitor,
  Moon,
  Palette,
  SlidersHorizontal,
  Sun,
  TriangleAlert,
  type LucideIcon,
} from "lucide-react";
import { useI18n, type TranslationKey } from "../i18n";
import { backend, errorMessage } from "../lib/backend";
import { createDefaultConfig, createDefaultOverlayLayout } from "../lib/defaults";
import {
  ACCENTS,
  type AccentName,
  type OverlayElementStyle,
  type ThemePreference,
} from "../lib/types";
import { cn } from "../lib/cn";
import { NumberInput } from "../components/number-input";
import {
  Button,
  Field,
  Notice,
  SelectedMark,
  SettingsCard,
  Slider,
  ToggleRow,
} from "../components/ui";
import type { PageProps } from "./general";

const THEME_ICONS: Record<ThemePreference, LucideIcon> = {
  dark: Moon,
  light: Sun,
  system: Monitor,
};

type EditorTab = "chip" | "answer" | "listening" | "confirm" | "frame";
type OverlayElementKey = Exclude<EditorTab, "frame">;

const EDITOR_TABS: EditorTab[] = ["chip", "answer", "listening", "confirm", "frame"];

const TAB_LABELS: Record<EditorTab, TranslationKey> = {
  chip: "appearance.editor.tabs.chip",
  answer: "appearance.editor.tabs.answer",
  listening: "appearance.editor.tabs.listening",
  confirm: "appearance.editor.tabs.confirm",
  frame: "appearance.editor.tabs.frame",
};

const RESET_LABELS: Record<OverlayElementKey, TranslationKey> = {
  chip: "appearance.editor.resetChip",
  answer: "appearance.editor.resetAnswer",
  listening: "appearance.editor.resetListening",
  confirm: "appearance.editor.resetConfirm",
};

const COLOR_PRESETS: { labelKey: TranslationKey; value: string }[] = [
  { labelKey: "appearance.editor.colors.amber", value: "#ffb020" },
  { labelKey: "appearance.editor.colors.indigo", value: "#6366f1" },
  { labelKey: "appearance.editor.colors.cyan", value: "#22d3ee" },
  { labelKey: "appearance.editor.colors.violet", value: "#9a76ff" },
  { labelKey: "appearance.editor.colors.green", value: "#48c78e" },
  { labelKey: "appearance.editor.colors.red", value: "#ff5640" },
];

function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

function ThemeThumb({
  variant,
  accent,
}: {
  variant: "dark" | "light" | "split";
  accent: AccentName;
}) {
  const pane = (theme: "dark" | "light", side: string) => (
    <span
      key={side}
      data-theme={theme}
      data-accent={accent}
      className="flex h-full w-full gap-1 bg-canvas p-1.5"
    >
      <span className="flex w-1/4 flex-col gap-1 rounded-md bg-sidebar p-1">
        <span className="h-1 w-full rounded-full bg-accent" />
        <span className="h-1 w-2/3 rounded-full bg-line-bright" />
        <span className="h-1 w-3/4 rounded-full bg-line-bright" />
      </span>
      <span className="flex flex-1 flex-col gap-1 rounded-md bg-surface p-1.5">
        <span className="h-1.5 w-1/2 rounded-full bg-primary/70" />
        <span className="h-1 w-full rounded-full bg-line-bright" />
        <span className="h-1 w-5/6 rounded-full bg-line-bright" />
        <span className="mt-auto h-2.5 w-1/3 rounded-full bg-accent" />
      </span>
    </span>
  );

  if (variant === "split") {
    return (
      <span className="flex h-full w-full overflow-hidden" aria-hidden="true">
        {pane("dark", "a")}
        {pane("light", "b")}
      </span>
    );
  }
  return (
    <span className="flex h-full w-full overflow-hidden" aria-hidden="true">
      {pane(variant, "a")}
    </span>
  );
}

function EditorSlider({
  id,
  label,
  value,
  min,
  max,
  step,
  display,
  onChange,
}: {
  id: string;
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  display: string;
  onChange: (value: number) => void;
}) {
  return (
    <div>
      <div className="flex items-center justify-between gap-3">
        <label htmlFor={id} className="text-[13px] font-medium text-secondary">
          {label}
        </label>
        <span className="rounded-full border border-line-strong bg-raised px-2.5 py-0.5 font-mono text-xs text-secondary">
          {display}
        </span>
      </div>
      <div className="mt-2 max-w-md">
        <Slider
          id={id}
          aria-label={label}
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={onChange}
        />
      </div>
    </div>
  );
}

function AccentPicker({
  color,
  onChange,
}: {
  color: string;
  onChange: (color: string) => void;
}) {
  const { t } = useI18n();
  const normalized = color.toLowerCase();
  const inputValue = /^#[0-9a-f]{6}$/i.test(normalized) ? normalized : "#ffb020";
  return (
    <div>
      <span className="text-[13px] font-medium text-secondary">
        {t("appearance.editor.accent")}
      </span>
      <div
        role="group"
        aria-label={t("appearance.editor.accent")}
        className="mt-2 flex flex-wrap items-center gap-2"
      >
        <button
          type="button"
          aria-pressed={color === ""}
          data-color=""
          onClick={() => onChange("")}
          className={cn(
            "inline-flex items-center gap-2 rounded-full border px-3 py-1.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
            color === ""
              ? "border-accent-border bg-accent-soft text-accent ring-2 ring-accent ring-offset-2 ring-offset-surface"
              : "border-line-strong bg-raised text-secondary hover:bg-hover hover:text-primary",
          )}
        >
          <span
            aria-hidden="true"
            className="size-3.5 rounded-full border border-line-strong"
            style={{ backgroundColor: "var(--pilot-accent)" }}
          />
          {t("appearance.editor.themeDefault")}
        </button>
        {COLOR_PRESETS.map((preset) => {
          const selected = normalized === preset.value;
          const label = t(preset.labelKey);
          return (
            <button
              key={preset.value}
              type="button"
              aria-label={label}
              title={label}
              aria-pressed={selected}
              data-color={preset.value}
              onClick={() => onChange(preset.value)}
              className={cn(
                "grid size-8 place-items-center rounded-full border transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                selected
                  ? "border-accent-border ring-2 ring-accent ring-offset-2 ring-offset-surface"
                  : "border-line-strong hover:border-line-bright",
              )}
            >
              <span
                aria-hidden="true"
                className="size-4 rounded-full"
                style={{ backgroundColor: preset.value }}
              />
            </button>
          );
        })}
        <label className="inline-flex items-center gap-2 rounded-full border border-line-strong bg-raised px-2 py-1 text-xs text-secondary">
          <input
            type="color"
            aria-label={t("appearance.editor.customColor")}
            value={inputValue}
            onChange={(event) => onChange(event.target.value.toLowerCase())}
            className="size-5 cursor-pointer rounded border-0 bg-transparent p-0"
          />
          <span className="font-mono text-[11px] text-muted">{inputValue}</span>
        </label>
      </div>
    </div>
  );
}

export function AppearancePage({ config, update }: PageProps) {
  const { t } = useI18n();
  const appearance = config.appearance;

  const configRef = useRef(config);
  configRef.current = config;

  const [editorActive, setEditorActive] = useState(false);
  const editorActiveRef = useRef(false);
  const [editorBusy, setEditorBusy] = useState(false);
  const [editorError, setEditorError] = useState<string | null>(null);
  const [editorTab, setEditorTab] = useState<EditorTab>("chip");
  const lastPreviewRef = useRef<typeof appearance | null>(null);

  const applyEditorActive = (active: boolean) => {
    editorActiveRef.current = active;
    setEditorActive(active);
  };

  // Pick up an editor session that is already running (for example after
  // navigating away and back to Appearance).
  useEffect(() => {
    let cancelled = false;
    backend
      .getOverlayEditor()
      .then((active) => {
        if (!cancelled) {
          editorActiveRef.current = active;
          setEditorActive(active);
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  // Keep the real desktop overlays in sync while the editor is open.
  useEffect(() => {
    if (!editorActive) {
      lastPreviewRef.current = null;
      return;
    }
    if (lastPreviewRef.current === config.appearance) return;
    lastPreviewRef.current = config.appearance;
    void backend.updateOverlayPreview(config.appearance).catch(() => undefined);
  }, [editorActive, config.appearance]);

  // Closing the editor on unmount is best-effort; the runtime owns the windows.
  useEffect(
    () => () => {
      if (editorActiveRef.current) {
        void backend.stopOverlayEditor().catch(() => undefined);
      }
    },
    [],
  );

  const handleOpenEditor = async () => {
    setEditorBusy(true);
    setEditorError(null);
    try {
      await backend.startOverlayEditor();
      const nextPreview = configRef.current.appearance;
      lastPreviewRef.current = nextPreview;
      applyEditorActive(true);
      await backend.updateOverlayPreview(nextPreview);
    } catch (error) {
      setEditorError(errorMessage(error));
    } finally {
      setEditorBusy(false);
    }
  };

  const handleCloseEditor = async () => {
    setEditorBusy(true);
    setEditorError(null);
    try {
      await backend.stopOverlayEditor();
      applyEditorActive(false);
    } catch (error) {
      setEditorError(errorMessage(error));
    } finally {
      setEditorBusy(false);
    }
  };

  const updateElement = (
    key: OverlayElementKey,
    mutator: (style: OverlayElementStyle) => void,
  ) => {
    update((draft) => {
      mutator(draft.appearance.overlays[key]);
    });
  };

  const resetElement = (key: OverlayElementKey) => {
    const defaults = createDefaultOverlayLayout();
    update((draft) => {
      draft.appearance.overlays[key] = { ...defaults[key] };
    });
  };

  const resetControlFrame = () => {
    const defaults = createDefaultConfig().appearance;
    update((draft) => {
      draft.appearance.overlays.control_frame = { ...defaults.overlays.control_frame };
      draft.appearance.control_frame_opacity = defaults.control_frame_opacity;
    });
  };

  const percent = (value: number) => Math.round(value * 100);

  const renderElementControls = (key: OverlayElementKey) => {
    const style = appearance.overlays[key];
    const idPrefix = `overlay-editor-${key}`;
    return (
      <div className="space-y-4">
        <EditorSlider
          id={`${idPrefix}-x`}
          label={t("appearance.editor.x")}
          value={style.x}
          min={0}
          max={1}
          step={0.01}
          display={t("appearance.editor.values.percent", { value: percent(style.x) })}
          onChange={(next) =>
            updateElement(key, (draft) => {
              draft.x = round2(next);
            })
          }
        />
        <EditorSlider
          id={`${idPrefix}-y`}
          label={t("appearance.editor.y")}
          value={style.y}
          min={0}
          max={1}
          step={0.01}
          display={t("appearance.editor.values.percent", { value: percent(style.y) })}
          onChange={(next) =>
            updateElement(key, (draft) => {
              draft.y = round2(next);
            })
          }
        />
        <EditorSlider
          id={`${idPrefix}-scale`}
          label={t("appearance.editor.scale")}
          value={style.scale}
          min={0.6}
          max={1.6}
          step={0.05}
          display={t("appearance.editor.values.percent", { value: percent(style.scale) })}
          onChange={(next) =>
            updateElement(key, (draft) => {
              draft.scale = round2(next);
            })
          }
        />
        <EditorSlider
          id={`${idPrefix}-opacity`}
          label={t("appearance.editor.opacity")}
          value={style.opacity}
          min={0.35}
          max={1}
          step={0.05}
          display={t("appearance.editor.values.percent", { value: percent(style.opacity) })}
          onChange={(next) =>
            updateElement(key, (draft) => {
              draft.opacity = round2(next);
            })
          }
        />
        {key === "confirm" ? (
          <p className="text-[13px] leading-relaxed text-muted">
            {t("appearance.editor.confirmColorNote")}
          </p>
        ) : (
          <AccentPicker
            color={style.color}
            onChange={(color) =>
              updateElement(key, (draft) => {
                draft.color = color;
              })
            }
          />
        )}
        <div className="pt-1">
          <Button variant="secondary" size="sm" onClick={() => resetElement(key)}>
            {t(RESET_LABELS[key])}
          </Button>
        </div>
      </div>
    );
  };

  const renderFrameControls = () => (
    <div className="space-y-4">
      <EditorSlider
        id="overlay-editor-frame-opacity"
        label={t("appearance.controlFrameOpacity.title")}
        value={appearance.control_frame_opacity}
        min={0.2}
        max={1}
        step={0.05}
        display={t("appearance.controlFrameOpacity.value", {
          value: percent(appearance.control_frame_opacity),
        })}
        onChange={(next) =>
          update((draft) => {
            draft.appearance.control_frame_opacity = round2(next);
          })
        }
      />
      <EditorSlider
        id="overlay-editor-frame-thickness"
        label={t("appearance.editor.thickness")}
        value={appearance.overlays.control_frame.thickness}
        min={0.5}
        max={2}
        step={0.05}
        display={t("appearance.editor.values.percent", {
          value: percent(appearance.overlays.control_frame.thickness),
        })}
        onChange={(next) =>
          update((draft) => {
            draft.appearance.overlays.control_frame.thickness = round2(next);
          })
        }
      />
      <AccentPicker
        color={appearance.overlays.control_frame.color}
        onChange={(color) =>
          update((draft) => {
            draft.appearance.overlays.control_frame.color = color;
          })
        }
      />
      <div className="pt-1">
        <Button variant="secondary" size="sm" onClick={resetControlFrame}>
          {t("appearance.editor.resetFrame")}
        </Button>
      </div>
    </div>
  );

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={Palette}
        title={t("appearance.theme.title")}
        description={t("appearance.theme.description")}
      >
        <div
          role="radiogroup"
          aria-label={t("appearance.theme.title")}
          className="grid gap-3 sm:grid-cols-3"
        >
          {(["dark", "light", "system"] as const).map((theme) => {
            const Icon = THEME_ICONS[theme];
            const selected = appearance.theme === theme;
            const label =
              theme === "dark"
                ? t("appearance.theme.dark")
                : theme === "light"
                  ? t("appearance.theme.light")
                  : t("appearance.theme.system");
            const hint =
              theme === "dark"
                ? t("appearance.theme.darkHint")
                : theme === "light"
                  ? t("appearance.theme.lightHint")
                  : t("appearance.theme.systemHint");
            return (
              <button
                key={theme}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() =>
                  update((draft) => {
                    draft.appearance.theme = theme;
                  })
                }
                className={cn(
                  "group rounded-xl border p-3 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                  selected
                    ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                )}
              >
                <span className="block h-24 overflow-hidden rounded-lg border border-line-strong shadow-[var(--pilot-shadow-inset)]">
                  <ThemeThumb
                    variant={theme === "system" ? "split" : theme}
                    accent={appearance.accent}
                  />
                </span>
                <span className="mt-3 flex items-center gap-2.5">
                  <span
                    aria-hidden="true"
                    className={cn(
                      "grid size-7 shrink-0 place-items-center rounded-lg border",
                      selected
                        ? "border-accent-border bg-accent text-on-accent"
                        : "border-line-strong bg-surface text-secondary",
                    )}
                  >
                    <Icon className="size-3.5" />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-sm font-semibold text-primary">{label}</span>
                    <span className="block truncate text-xs text-muted">{hint}</span>
                  </span>
                  <SelectedMark selected={selected} />
                </span>
              </button>
            );
          })}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Palette}
        title={t("appearance.accent.title")}
        description={t("appearance.accent.description")}
      >
        <div
          role="radiogroup"
          aria-label={t("appearance.accent.title")}
          className="grid grid-cols-2 gap-3 sm:grid-cols-4"
        >
          {ACCENTS.map((accent) => {
            const selected = appearance.accent === accent;
            const name = t(`appearance.accents.${accent}`);
            return (
              <button
                key={accent}
                type="button"
                role="radio"
                aria-checked={selected}
                aria-label={name}
                data-accent={accent}
                onClick={() =>
                  update((draft) => {
                    draft.appearance.accent = accent;
                  })
                }
                className={cn(
                  "flex items-center gap-3 rounded-xl border px-3.5 py-3 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                  selected
                    ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "grid size-8 shrink-0 place-items-center rounded-full bg-accent text-on-accent shadow-[0_6px_16px_-6px_var(--pilot-accent-glow)] transition-transform",
                    selected ? "scale-100" : "scale-95 opacity-90 group-hover:scale-100",
                  )}
                >
                  {selected ? <Check className="size-4" strokeWidth={3} /> : null}
                </span>
                <span className="min-w-0 flex-1 truncate text-sm font-medium text-primary">
                  {name}
                </span>
              </button>
            );
          })}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Layers}
        title={t("appearance.overlays.title")}
        description={t("appearance.overlays.description")}
      >
        <div className="divide-y divide-line">
          <ToggleRow
            title={t("appearance.listeningAnimation.title")}
            description={t("appearance.listeningAnimation.description")}
            checked={appearance.listening_animation}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.appearance.listening_animation = checked;
              })
            }
          />
          <ToggleRow
            title={t("appearance.controlFrame.title")}
            description={t("appearance.controlFrame.description")}
            checked={appearance.control_frame}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.appearance.control_frame = checked;
              })
            }
          />
          <div className="pt-3.5">
            <Field
              label={t("appearance.linger.label")}
              hint={t("appearance.linger.hint")}
              htmlFor="appearance-response-linger"
            >
              <div className="flex items-center gap-2">
                <NumberInput
                  id="appearance-response-linger"
                  value={appearance.response_linger_secs}
                  min={0}
                  max={3600}
                  step={5}
                  onCommit={(value) =>
                    update((draft) => {
                      draft.appearance.response_linger_secs = value;
                    })
                  }
                />
                <span className="text-[13px] text-muted">s</span>
              </div>
            </Field>
          </div>
          <div className="flex flex-col gap-3 pt-3.5 sm:flex-row sm:items-center sm:justify-between">
            <p className="max-w-[58ch] text-[13px] leading-relaxed text-muted">
              {t("appearance.overlays.hint")}
            </p>
            <Button
              variant={editorActive ? "danger-soft" : "primary"}
              disabled={editorBusy}
              onClick={() => {
                void (editorActive ? handleCloseEditor() : handleOpenEditor());
              }}
            >
              {editorActive ? (
                <Check aria-hidden="true" />
              ) : (
                <SlidersHorizontal aria-hidden="true" />
              )}
              {editorActive ? t("appearance.editor.close") : t("appearance.editor.open")}
            </Button>
          </div>
        </div>
        {editorError ? (
          <Notice
            tone="danger"
            icon={TriangleAlert}
            title={t("appearance.editor.errorTitle")}
            className="mt-4"
          >
            {editorError}
          </Notice>
        ) : null}
      </SettingsCard>

      {editorActive ? (
        <SettingsCard
          icon={SlidersHorizontal}
          title={t("appearance.editor.title")}
          description={t("appearance.editor.description")}
          action={
            <Button
              variant="secondary"
              size="sm"
              disabled={editorBusy}
              onClick={() => {
                void handleCloseEditor();
              }}
            >
              {t("appearance.editor.done")}
            </Button>
          }
        >
          <div className="space-y-4">
            <Notice tone="info" icon={Monitor}>
              {t("appearance.editor.notice")}
            </Notice>
            <div
              role="tablist"
              aria-label={t("appearance.editor.tabsLabel")}
              className="inline-flex flex-wrap items-center gap-1 rounded-xl border border-line bg-input p-1"
            >
              {EDITOR_TABS.map((tab) => {
                const active = editorTab === tab;
                return (
                  <button
                    key={tab}
                    type="button"
                    role="tab"
                    id={`overlay-editor-tab-${tab}`}
                    aria-selected={active}
                    aria-controls="overlay-editor-panel"
                    onClick={() => setEditorTab(tab)}
                    className={cn(
                      "inline-flex h-8 items-center rounded-lg px-3 text-[13px] font-medium transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
                      active
                        ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                        : "text-muted hover:bg-hover hover:text-primary",
                    )}
                  >
                    {t(TAB_LABELS[tab])}
                  </button>
                );
              })}
            </div>
            <div
              role="tabpanel"
              id="overlay-editor-panel"
              aria-labelledby={`overlay-editor-tab-${editorTab}`}
              className="space-y-4"
            >
              {editorTab === "frame"
                ? renderFrameControls()
                : renderElementControls(editorTab)}
            </div>
          </div>
        </SettingsCard>
      ) : null}
    </div>
  );
}
