import {
  Check,
  ChevronsDown,
  ChevronsUp,
  Eye,
  Layers,
  Monitor,
  Moon,
  Palette,
  Sun,
  type LucideIcon,
} from "lucide-react";
import { useI18n } from "../i18n";
import {
  ACCENTS,
  THEMES,
  type AccentName,
  type ChipPosition,
  type ThemePreference,
} from "../lib/types";
import { cn } from "../lib/cn";
import {
  Badge,
  Segmented,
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

export function AppearancePage({ config, update }: PageProps) {
  const { t } = useI18n();
  const appearance = config.appearance;
  const opacityPercent = Math.round(appearance.control_frame_opacity * 100);
  const chipBottom = appearance.chip_position === "bottom";

  const chipPositionOptions: { value: ChipPosition; label: string; icon: LucideIcon }[] = [
    { value: "bottom", label: t("appearance.chipPosition.bottom"), icon: ChevronsDown },
    { value: "top", label: t("appearance.chipPosition.top"), icon: ChevronsUp },
  ];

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
          {THEMES.map((theme) => {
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
          <div className="py-3.5">
            <div className="flex items-center justify-between gap-3">
              <label
                htmlFor="appearance-frame-opacity"
                className={cn(
                  "text-sm font-medium",
                  appearance.control_frame ? "text-primary" : "text-muted",
                )}
              >
                {t("appearance.controlFrameOpacity.title")}
              </label>
              <span className="rounded-full border border-line-strong bg-raised px-2.5 py-0.5 font-mono text-xs text-secondary">
                {t("appearance.controlFrameOpacity.value", { value: opacityPercent })}
              </span>
            </div>
            <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
              {t("appearance.controlFrameOpacity.description")}
            </p>
            <div className="mt-2.5 max-w-md">
              <Slider
                id="appearance-frame-opacity"
                aria-label={t("appearance.controlFrameOpacity.title")}
                min={0.2}
                max={1}
                step={0.05}
                value={appearance.control_frame_opacity}
                disabled={!appearance.control_frame}
                onChange={(next) =>
                  update((draft) => {
                    draft.appearance.control_frame_opacity = Math.round(next * 100) / 100;
                  })
                }
              />
              <div className="mt-0.5 flex justify-between font-mono text-[11px] text-faint">
                <span>20%</span>
                <span>100%</span>
              </div>
            </div>
          </div>
          <div className="flex flex-col gap-2.5 py-3.5 last:pb-0">
            <div>
              <span className="text-sm font-medium text-primary">
                {t("appearance.chipPosition.title")}
              </span>
              <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
                {t("appearance.chipPosition.description")}
              </p>
            </div>
            <Segmented
              ariaLabel={t("appearance.chipPosition.title")}
              value={appearance.chip_position}
              onChange={(value) =>
                update((draft) => {
                  draft.appearance.chip_position = value;
                })
              }
              options={chipPositionOptions}
            />
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Eye}
        title={t("appearance.preview.title")}
        description={t("appearance.preview.description")}
      >
        <div
          role="group"
          aria-label={t("appearance.preview.desktop")}
          className="pilot-wallpaper relative h-[360px] overflow-hidden rounded-2xl border border-line-strong"
        >
          {/* Faint mock windows to suggest a desktop */}
          <div aria-hidden="true" className="absolute inset-0 opacity-70">
            <div className="pilot-glass absolute left-[7%] top-[22%] h-[46%] w-[40%] rounded-xl opacity-50" />
            <div className="pilot-glass absolute right-[8%] top-[30%] h-[40%] w-[32%] rounded-xl opacity-40" />
          </div>

          {/* Control frame glow */}
          {appearance.control_frame ? (
            <div
              data-testid="preview-control-frame"
              data-opacity={appearance.control_frame_opacity}
              aria-hidden="true"
              className="pilot-anim-glow pointer-events-none absolute inset-0 rounded-2xl"
              style={{
                boxShadow: `inset 0 0 0 2px rgb(var(--pilot-accent-rgb) / ${appearance.control_frame_opacity}), inset 0 0 46px rgb(var(--pilot-accent-rgb) / ${appearance.control_frame_opacity * 0.38})`,
              }}
            />
          ) : null}
          {appearance.control_frame ? (
            <div className="pilot-glass absolute left-1/2 top-3 flex max-w-[90%] -translate-x-1/2 items-center gap-2 rounded-full px-3 py-1.5 text-[11px] font-medium text-primary shadow-[var(--pilot-shadow-pop)]">
              <span
                aria-hidden="true"
                className="pilot-anim-dot size-2 shrink-0 rounded-full bg-accent shadow-[0_0_10px_var(--pilot-accent-glow)]"
              />
              <span className="truncate">{t("appearance.preview.controlFrame")}</span>
            </div>
          ) : null}

          {/* Response chip */}
          <div
            data-testid="preview-chip"
            data-position={appearance.chip_position}
            className={cn(
              "pilot-glass absolute left-1/2 w-[min(82%,440px)] -translate-x-1/2 rounded-2xl px-4 py-3 shadow-[var(--pilot-shadow-pop)] transition-all duration-300",
              chipBottom ? "bottom-[74px]" : "top-14",
            )}
            style={{ backgroundColor: "var(--pilot-preview-chip-bg)" }}
          >
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="grid size-6 place-items-center rounded-lg bg-accent text-on-accent"
              >
                <svg viewBox="0 0 24 24" className="size-3.5" fill="none" aria-hidden="true">
                  <path
                    d="M12 3 4.5 20l7.5-4 7.5 4L12 3Z"
                    fill="currentColor"
                    stroke="currentColor"
                    strokeWidth="1.5"
                    strokeLinejoin="round"
                  />
                </svg>
              </span>
              <span className="text-[13px] font-semibold text-primary">
                {t("appearance.preview.chipTitle")}
              </span>
              <Badge variant="accent" className="ml-auto">
                {chipBottom ? (
                  <ChevronsDown className="size-3" aria-hidden="true" />
                ) : (
                  <ChevronsUp className="size-3" aria-hidden="true" />
                )}
                {chipBottom
                  ? t("appearance.chipPosition.bottom")
                  : t("appearance.chipPosition.top")}
              </Badge>
            </div>
            <p className="mt-2 text-[13px] leading-relaxed text-secondary">
              {t("appearance.preview.chipMessage")}
            </p>
          </div>

          {/* Listening pill */}
          {appearance.listening_animation ? (
            <div
              data-testid="preview-listening"
              className="pilot-glass absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-3 rounded-full py-2.5 pl-3.5 pr-5 shadow-[var(--pilot-shadow-pop)]"
            >
              <span aria-hidden="true" className="relative grid size-8 shrink-0 place-items-center">
                <span className="pilot-anim-ring absolute inset-0 rounded-full bg-accent/35" />
                <span className="pilot-anim-orb absolute inset-0 rounded-full bg-accent shadow-[0_0_22px_var(--pilot-accent-glow)]" />
                <span className="relative size-2.5 rounded-full bg-on-accent/85" />
              </span>
              <span aria-hidden="true" className="flex h-5 items-center gap-[3px]">
                {[0, 1, 2, 3, 4].map((bar) => (
                  <span
                    key={bar}
                    className="pilot-anim-bar block w-[3px] rounded-full bg-accent"
                    style={{
                      height: `${[10, 18, 14, 20, 11][bar]}px`,
                      animationDelay: `${bar * 0.12}s`,
                    }}
                  />
                ))}
              </span>
              <span className="min-w-0">
                <span className="block text-[13px] font-semibold leading-tight text-primary">
                  {t("appearance.preview.listening")}
                </span>
                <span className="block max-w-[230px] truncate text-xs leading-tight text-muted">
                  {t("appearance.preview.transcript")}
                </span>
              </span>
            </div>
          ) : null}
        </div>

        <div className="mt-4 flex flex-wrap items-center gap-2">
          <Badge variant="neutral">
            {appearance.theme === "dark"
              ? t("appearance.theme.dark")
              : appearance.theme === "light"
                ? t("appearance.theme.light")
                : t("appearance.theme.system")}
          </Badge>
          <Badge variant="accent">{t(`appearance.accents.${appearance.accent}`)}</Badge>
          {appearance.listening_animation ? (
            <Badge variant="outline">{t("appearance.listeningAnimation.title")}</Badge>
          ) : null}
          {appearance.control_frame ? (
            <Badge variant="outline">
              {t("appearance.controlFrame.title")} · {opacityPercent}%
            </Badge>
          ) : null}
          <Badge variant="outline">
            {t("appearance.chipPosition.title")}:{" "}
            {appearance.chip_position === "bottom"
              ? t("appearance.chipPosition.bottom")
              : t("appearance.chipPosition.top")}
          </Badge>
        </div>
      </SettingsCard>
    </div>
  );
}
