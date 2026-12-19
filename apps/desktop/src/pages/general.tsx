import { Languages, Monitor, Power } from "lucide-react";
import { useI18n } from "../i18n";
import {
  LANGUAGES,
  type AppLanguage,
  type MonitorMode,
  type PilotConfig,
} from "../lib/types";
import { cn } from "../lib/cn";
import { UpdatesCard } from "../components/updates-card";
import { Segmented, SelectedMark, SettingsCard, ToggleRow } from "../components/ui";

export interface PageProps {
  config: PilotConfig;
  update: (mutator: (draft: PilotConfig) => void) => void;
}

export interface GeneralPageProps extends PageProps {
  currentVersion: string;
  pendingCheckId: number | null;
  onCheckHandled: () => void;
}

export function GeneralPage({
  config,
  update,
  currentVersion,
  pendingCheckId,
  onCheckHandled,
}: GeneralPageProps) {
  const { t } = useI18n();

  const setLanguage = (language: AppLanguage) => {
    update((draft) => {
      draft.general.language = language;
    });
  };

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={Languages}
        title={t("general.language.title")}
        description={t("general.language.description")}
      >
        <div
          role="radiogroup"
          aria-label={t("general.language.title")}
          className="grid gap-3 sm:grid-cols-2"
        >
          {LANGUAGES.map((language) => {
            const selected = config.general.language === language;
            const name = language === "en" ? t("general.language.en") : t("general.language.cs");
            const hint =
              language === "en" ? t("general.language.enHint") : t("general.language.csHint");
            return (
              <button
                key={language}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => setLanguage(language)}
                className={cn(
                  "group flex items-center justify-between gap-3 rounded-xl border px-4 py-3.5 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                  selected
                    ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                )}
              >
                <span className="min-w-0">
                  <span
                    className={cn(
                      "block text-sm font-semibold",
                      selected ? "text-primary" : "text-primary/90",
                    )}
                  >
                    {name}
                  </span>
                  <span className="mt-0.5 block text-xs text-muted">{hint}</span>
                </span>
                <SelectedMark selected={selected} />
              </button>
            );
          })}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Monitor}
        title={t("general.monitor.title")}
        description={t("general.monitor.description")}
      >
        <Segmented<MonitorMode>
          ariaLabel={t("general.monitor.title")}
          value={config.general.monitor_mode}
          onChange={(value) =>
            update((draft) => {
              draft.general.monitor_mode = value;
            })
          }
          options={[
            { value: "active", label: t("general.monitor.active") },
            { value: "primary", label: t("general.monitor.primary") },
          ]}
        />
        <p className="mt-3 max-w-[62ch] text-[13px] leading-relaxed text-muted">
          {config.general.monitor_mode === "primary"
            ? t("general.monitor.primaryHint")
            : t("general.monitor.activeHint")}
        </p>
      </SettingsCard>

      <SettingsCard
        icon={Power}
        title={t("general.startup.title")}
        description={t("general.startup.description")}
      >
        <div className="divide-y divide-line">
          <ToggleRow
            title={t("general.startWithWindows.title")}
            description={t("general.startWithWindows.description")}
            checked={config.general.start_with_windows}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.general.start_with_windows = checked;
              })
            }
          />
          <ToggleRow
            title={t("general.closeToTray.title")}
            description={t("general.closeToTray.description")}
            checked={config.general.close_to_tray}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.general.close_to_tray = checked;
              })
            }
          />
          <ToggleRow
            title={t("general.checkUpdatesOnStart.title")}
            description={t("general.checkUpdatesOnStart.description")}
            checked={config.general.check_updates_on_start}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.general.check_updates_on_start = checked;
              })
            }
          />
        </div>
      </SettingsCard>

      <UpdatesCard
        pendingCheckId={pendingCheckId}
        onCheckHandled={onCheckHandled}
        currentVersion={currentVersion}
      />
    </div>
  );
}
