import { useCallback, useEffect, useId, useState } from "react";
import {
  CalendarClock,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Trash2,
  TriangleAlert,
  Zap,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { cn } from "../lib/cn";
import type { Automation, NewAutomation } from "../lib/types";
import {
  Badge,
  Button,
  Field,
  Input,
  Notice,
  Select,
  SettingsCard,
  type SelectOption,
} from "../components/ui";
import type { PageProps } from "./general";

function formatLocal(epoch: number, locale: string): string {
  if (!epoch) return "—";
  try {
    return new Date(epoch * 1000).toLocaleString(locale === "cs" ? "cs-CZ" : "en-US", {
      dateStyle: "medium",
      timeStyle: "short",
    });
  } catch {
    return new Date(epoch * 1000).toLocaleString();
  }
}

export function AutomationsPage(_props: PageProps) {
  const { t, language } = useI18n();
  const baseId = useId();
  const instructionId = `${baseId}-instruction`;
  const kindId = `${baseId}-kind`;
  const intervalId = `${baseId}-interval`;
  const timeId = `${baseId}-time`;
  const runAtId = `${baseId}-run-at`;

  const [entries, setEntries] = useState<Automation[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const [instruction, setInstruction] = useState("");
  const [kind, setKind] = useState<"interval" | "daily" | "once">("interval");
  const [intervalMinutes, setIntervalMinutes] = useState("5");
  const [timeOfDay, setTimeOfDay] = useState("08:00");
  const [runAt, setRunAt] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const next = await backend.getAutomations();
      setEntries(Array.isArray(next) ? next : []);
    } catch (err) {
      setLoadError(errorMessage(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const addAutomation = async () => {
    if (!instruction.trim()) {
      setActionError(t("automations.form.invalidInstruction"));
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      const input: NewAutomation = {
        instruction: instruction.trim(),
        scheduleKind: kind,
        intervalMinutes: kind === "interval" ? Number(intervalMinutes) : undefined,
        timeOfDay: kind === "daily" ? timeOfDay : undefined,
        runAt: kind === "once" ? runAt : undefined,
      };
      const next = await backend.addAutomation(input);
      setEntries(next);
      setInstruction("");
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const toggleEnabled = async (entry: Automation) => {
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.setAutomationEnabled(entry.id, !entry.enabled);
      setEntries(next);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: number) => {
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.deleteAutomation(id);
      setEntries(next);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const runNow = async (id: number) => {
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.runAutomationNow(id);
      setEntries(next);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const kindOptions: SelectOption[] = [
    { value: "interval", label: t("automations.form.kinds.interval") },
    { value: "daily", label: t("automations.form.kinds.daily") },
    { value: "once", label: t("automations.form.kinds.once") },
  ];

  const scheduleText = (entry: Automation): string => {
    if (entry.schedule_kind === "interval") {
      const seconds = Math.max(1, entry.interval_seconds);
      if (seconds % 3600 === 0) {
        return t("automations.schedule.everyHours", { count: seconds / 3600 });
      }
      if (seconds % 60 === 0) {
        return t("automations.schedule.everyMinutes", { count: seconds / 60 });
      }
      return t("automations.schedule.everySeconds", { count: seconds });
    }
    if (entry.schedule_kind === "daily") {
      return t("automations.schedule.daily", { time: entry.time_of_day });
    }
    return t("automations.schedule.once", {
      time: formatLocal(entry.next_run_at, language),
    });
  };

  const sorted = [...entries].sort((a, b) => a.id - b.id);

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={CalendarClock}
        title={t("automations.about.title")}
        description={t("automations.about.description")}
      >
        <Notice tone="info" icon={TriangleAlert}>
          {t("automations.about.notice")}
        </Notice>
      </SettingsCard>

      <SettingsCard
        icon={CalendarClock}
        title={t("automations.list.title")}
        description={t("automations.list.description")}
        action={
          <div className="flex items-center gap-2">
            <Badge variant="neutral">
              {t("automations.list.count", { count: sorted.length })}
            </Badge>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => void load()}
              disabled={loading || busy}
            >
              <RefreshCw aria-hidden="true" className={cn(loading && "pilot-anim-spin")} />
              {t("automations.list.refresh")}
            </Button>
          </div>
        }
      >
        {loadError ? (
          <Notice tone="danger" icon={TriangleAlert} title={t("automations.list.loadError")}>
            <p className="font-mono text-xs">{loadError}</p>
          </Notice>
        ) : loading && sorted.length === 0 ? (
          <p className="text-[13px] text-muted">{t("automations.list.loading")}</p>
        ) : sorted.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-line-strong bg-raised/60 px-4 py-7 text-center">
            <CalendarClock aria-hidden="true" className="size-5 text-faint" />
            <p className="text-[13px] text-muted">{t("automations.list.empty")}</p>
          </div>
        ) : (
          <ul className="divide-y divide-line rounded-xl border border-line bg-raised/50">
            {sorted.map((entry) => (
              <li key={entry.id} className="px-4 py-3.5">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1">
                    <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-primary">
                      <span className="font-mono text-xs text-faint">#{entry.id}</span>
                      <Badge variant={entry.enabled ? "success" : "neutral"}>
                        {entry.enabled
                          ? t("automations.list.enabled")
                          : t("automations.list.paused")}
                      </Badge>
                      <span>{scheduleText(entry)}</span>
                    </p>
                    <p className="mt-1.5 break-words text-[13px] leading-relaxed text-secondary">
                      {entry.instruction}
                    </p>
                    <p className="mt-2 text-xs text-muted">
                      {entry.enabled
                        ? t("automations.list.nextRun", {
                            time: formatLocal(entry.next_run_at, language),
                          })
                        : t("automations.list.pausedHint")}
                      {entry.last_status
                        ? ` · ${t("automations.list.lastRun", {
                            status: entry.last_status,
                            time: entry.last_run_at
                              ? formatLocal(entry.last_run_at, language)
                              : "—",
                          })}`
                        : ""}
                      {entry.last_summary ? ` — ${entry.last_summary}` : ""}
                    </p>
                  </div>
                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={
                        entry.enabled
                          ? t("automations.list.pause", { id: entry.id })
                          : t("automations.list.resume", { id: entry.id })
                      }
                      title={
                        entry.enabled
                          ? t("automations.list.pause", { id: entry.id })
                          : t("automations.list.resume", { id: entry.id })
                      }
                      onClick={() => void toggleEnabled(entry)}
                      disabled={busy}
                    >
                      {entry.enabled ? (
                        <Pause aria-hidden="true" />
                      ) : (
                        <Play aria-hidden="true" />
                      )}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => void runNow(entry.id)}
                      disabled={busy}
                      title={t("automations.list.runNow", { id: entry.id })}
                    >
                      <Zap aria-hidden="true" />
                      {t("automations.list.runNowShort")}
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={t("automations.list.remove", { id: entry.id })}
                      title={t("automations.list.remove", { id: entry.id })}
                      onClick={() => void remove(entry.id)}
                      disabled={busy}
                      className="text-muted hover:bg-danger-bg hover:text-danger"
                    >
                      <Trash2 aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              </li>
            ))}
          </ul>
        )}
      </SettingsCard>

      <SettingsCard
        icon={Plus}
        title={t("automations.form.title")}
        description={t("automations.form.description")}
      >
        <form
          className="grid gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            void addAutomation();
          }}
        >
          <Field label={t("automations.form.instructionLabel")} htmlFor={instructionId}>
            <Input
              id={instructionId}
              value={instruction}
              placeholder={t("automations.form.instructionPlaceholder")}
              onChange={(event) => {
                setInstruction(event.target.value);
                if (actionError) setActionError(null);
              }}
              autoComplete="off"
              maxLength={1200}
            />
          </Field>
          <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
            <Field label={t("automations.form.kindLabel")} htmlFor={kindId}>
              <Select
                id={kindId}
                value={kind}
                options={kindOptions}
                onChange={(event) =>
                  setKind(event.target.value as "interval" | "daily" | "once")
                }
              />
            </Field>
            {kind === "interval" ? (
              <Field label={t("automations.form.intervalLabel")} htmlFor={intervalId}>
                <Input
                  id={intervalId}
                  type="number"
                  min={1}
                  max={44640}
                  value={intervalMinutes}
                  onChange={(event) => setIntervalMinutes(event.target.value)}
                />
              </Field>
            ) : null}
            {kind === "daily" ? (
              <Field label={t("automations.form.timeLabel")} htmlFor={timeId}>
                <Input
                  id={timeId}
                  type="time"
                  value={timeOfDay}
                  onChange={(event) => setTimeOfDay(event.target.value)}
                />
              </Field>
            ) : null}
            {kind === "once" ? (
              <Field label={t("automations.form.runAtLabel")} htmlFor={runAtId}>
                <Input
                  id={runAtId}
                  type="datetime-local"
                  value={runAt}
                  onChange={(event) => setRunAt(event.target.value)}
                />
              </Field>
            ) : null}
          </div>
          <div className="flex items-center justify-between gap-3">
            <p className="text-xs leading-relaxed text-muted">
              {t("automations.form.hint")}
            </p>
            <Button type="submit" variant="secondary" size="md" disabled={busy}>
              <Plus aria-hidden="true" />
              {t("automations.form.add")}
            </Button>
          </div>
        </form>
        {actionError ? (
          <p role="alert" className="mt-2 text-xs font-medium text-danger">
            {actionError}
          </p>
        ) : null}
      </SettingsCard>
    </div>
  );
}
