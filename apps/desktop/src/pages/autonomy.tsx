import { useCallback, useEffect, useId, useState } from "react";
import {
  CheckCircle2,
  Flame,
  Hand,
  History,
  Lightbulb,
  Plus,
  RefreshCw,
  Rocket,
  RotateCcw,
  Shield,
  ShieldAlert,
  StickyNote,
  Trash2,
  TriangleAlert,
  type LucideIcon,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { AUTONOMY_LEVELS, type AutonomyLevel, type PilotConfig } from "../lib/types";
import { cn } from "../lib/cn";
import {
  Badge,
  Button,
  Field,
  Input,
  Notice,
  SelectedMark,
  SettingsCard,
  ToggleRow,
} from "../components/ui";
import type { PageProps } from "./general";

const LEVEL_ICONS: Record<AutonomyLevel, LucideIcon> = {
  0: Lightbulb,
  1: Hand,
  2: Shield,
  3: Rocket,
  4: Flame,
};

function createDefaultAutonomy(): PilotConfig["autonomy"] {
  return {
    level: 2,
    allow_passwords: false,
    allow_payments: false,
    allow_terminal: false,
    allow_send_without_confirm: false,
    per_app_notes: [],
  };
}

export function AutonomyPage({ config, update }: PageProps) {
  const { t } = useI18n();
  const autonomy = config.autonomy;
  const level = autonomy.level;

  const [appName, setAppName] = useState("");
  const [noteText, setNoteText] = useState("");
  const [noteError, setNoteError] = useState<string | null>(null);
  const [resetFlash, setResetFlash] = useState(false);

  const [auditEntries, setAuditEntries] = useState<string[] | null>(null);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [auditLoading, setAuditLoading] = useState(false);

  const baseId = useId();
  const appInputId = `${baseId}-app`;
  const noteInputId = `${baseId}-note`;

  const loadAudit = useCallback(async () => {
    setAuditLoading(true);
    setAuditError(null);
    try {
      const entries = await backend.getAuditLog();
      setAuditEntries(Array.isArray(entries) ? entries.filter((entry) => typeof entry === "string") : []);
    } catch (err) {
      setAuditError(errorMessage(err));
      setAuditEntries(null);
    } finally {
      setAuditLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadAudit();
  }, [loadAudit]);

  const setLevel = (next: AutonomyLevel) => {
    setResetFlash(false);
    update((draft) => {
      draft.autonomy.level = next;
      if (next < 3) {
        draft.autonomy.allow_passwords = false;
        draft.autonomy.allow_send_without_confirm = false;
      }
      if (next >= 4) {
        draft.autonomy.allow_send_without_confirm = true;
      }
      if (next < 4) {
        draft.autonomy.allow_payments = false;
        draft.autonomy.allow_terminal = false;
      }
    });
  };

  const passwordsAvailable = level >= 3;
  const passwordsChecked = passwordsAvailable && autonomy.allow_passwords;

  const sendAvailable = level >= 3;
  const sendAlways = level >= 4;
  const sendChecked = sendAlways ? true : sendAvailable && autonomy.allow_send_without_confirm;

  const paymentsAvailable = level >= 4;
  const paymentsChecked = paymentsAvailable && autonomy.allow_payments;

  const terminalAvailable = level >= 4;
  const terminalChecked = terminalAvailable && autonomy.allow_terminal;

  const entries = [...autonomy.per_app_notes].sort((a, b) => a.app.localeCompare(b.app));

  const addNote = () => {
    const app = appName.trim();
    const note = noteText.trim();
    if (!app || !note) {
      setNoteError(t("autonomy.notes.invalid"));
      return;
    }
    setNoteError(null);
    setResetFlash(false);
    update((draft) => {
      const existing = draft.autonomy.per_app_notes.findIndex(
        (entry) => entry.app.toLowerCase() === app.toLowerCase(),
      );
      if (existing >= 0) {
        draft.autonomy.per_app_notes[existing] = { app, note };
      } else {
        draft.autonomy.per_app_notes.push({ app, note });
      }
    });
    setAppName("");
    setNoteText("");
  };

  const removeNote = (app: string) => {
    setResetFlash(false);
    update((draft) => {
      draft.autonomy.per_app_notes = draft.autonomy.per_app_notes.filter(
        (entry) => entry.app !== app,
      );
    });
  };

  const resetAutonomy = () => {
    update((draft) => {
      draft.autonomy = createDefaultAutonomy();
    });
    setResetFlash(true);
    setNoteError(null);
  };

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={Shield}
        title={t("autonomy.level.title")}
        description={t("autonomy.level.description")}
        action={
          <Badge variant="accent">
            {t("autonomy.level.current", {
              level,
              name: t(`autonomy.levels.${level}.name`),
            })}
          </Badge>
        }
      >
        <div
          role="radiogroup"
          aria-label={t("autonomy.level.groupsLabel")}
          className="space-y-2.5"
        >
          {AUTONOMY_LEVELS.map((candidate) => {
            const Icon = LEVEL_ICONS[candidate];
            const selected = level === candidate;
            const extreme = candidate >= 4;
            return (
              <button
                key={candidate}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => setLevel(candidate)}
                className={cn(
                  "group flex w-full items-start gap-3.5 rounded-xl border p-4 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                  selected
                    ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "mt-0.5 grid size-9 shrink-0 place-items-center rounded-xl border transition-colors",
                    selected
                      ? extreme
                        ? "border-warning-border bg-warning-bg text-warning"
                        : "border-accent-border bg-accent text-on-accent"
                      : "border-line-strong bg-surface text-secondary group-hover:text-primary",
                  )}
                >
                  <Icon className="size-[18px]" />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-semibold text-primary">
                      {t(`autonomy.levels.${candidate}.name`)}
                    </span>
                    <Badge variant={selected ? "accent" : "outline"}>
                      {t("autonomy.level.badge", { level: candidate })}
                    </Badge>
                    {candidate === 2 ? (
                      <Badge variant="success">{t("autonomy.level.recommended")}</Badge>
                    ) : null}
                  </span>
                  <span className="mt-1 block text-[13px] leading-relaxed text-secondary">
                    {t(`autonomy.levels.${candidate}.description`)}
                  </span>
                  <span className="mt-2.5 grid gap-1.5 text-xs leading-relaxed sm:grid-cols-2">
                    <span className="flex items-start gap-1.5 text-muted">
                      <CheckCircle2
                        aria-hidden="true"
                        className="mt-0.5 size-3.5 shrink-0 text-success"
                      />
                      <span>
                        <span className="font-medium text-secondary">
                          {t("autonomy.level.runs")}:
                        </span>{" "}
                        {t(`autonomy.levels.${candidate}.runs`)}
                      </span>
                    </span>
                    <span className="flex items-start gap-1.5 text-muted">
                      <ShieldAlert
                        aria-hidden="true"
                        className="mt-0.5 size-3.5 shrink-0 text-warning"
                      />
                      <span>
                        <span className="font-medium text-secondary">
                          {t("autonomy.level.confirms")}:
                        </span>{" "}
                        {t(`autonomy.levels.${candidate}.confirms`)}
                      </span>
                    </span>
                  </span>
                </span>
                <span className="mt-1">
                  <SelectedMark selected={selected} />
                </span>
              </button>
            );
          })}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={ShieldAlert}
        title={t("autonomy.safety.title")}
        description={t("autonomy.safety.description")}
      >
        <div className="divide-y divide-line">
          <div className="py-4 first:pt-0">
            <ToggleRow
              className="py-0"
              title={t("autonomy.passwords.title")}
              description={t("autonomy.passwords.description")}
              checked={passwordsChecked}
              disabled={!passwordsAvailable}
              tone={passwordsChecked ? "warning" : "accent"}
              onCheckedChange={(checked) => {
                setResetFlash(false);
                update((draft) => {
                  draft.autonomy.allow_passwords = checked;
                });
              }}
              footnote={
                passwordsAvailable ? undefined : (
                  <span className="inline-flex items-center gap-1.5">
                    <ShieldAlert aria-hidden="true" className="size-3.5" />
                    {t("autonomy.passwords.locked")}
                  </span>
                )
              }
            />
            {passwordsChecked ? (
              <Notice tone="warning" icon={TriangleAlert} className="mt-3">
                {t("autonomy.passwords.warning")}
              </Notice>
            ) : null}
          </div>

          <div className="py-4">
            <ToggleRow
              className="py-0"
              title={t("autonomy.send.title")}
              description={t("autonomy.send.description")}
              checked={sendChecked}
              disabled={!sendAvailable || sendAlways}
              tone={sendChecked ? "warning" : "accent"}
              onCheckedChange={(checked) => {
                setResetFlash(false);
                update((draft) => {
                  draft.autonomy.allow_send_without_confirm = checked;
                });
              }}
              footnote={
                !sendAvailable ? (
                  <span className="inline-flex items-center gap-1.5">
                    <ShieldAlert aria-hidden="true" className="size-3.5" />
                    {t("autonomy.send.locked")}
                  </span>
                ) : sendAlways ? (
                  t("autonomy.send.always")
                ) : sendChecked ? (
                  <span className="text-warning">{t("autonomy.send.active")}</span>
                ) : (
                  t("autonomy.send.inactive")
                )
              }
            />
          </div>

          <div className="py-4">
            <ToggleRow
              className="py-0"
              title={t("autonomy.terminal.title")}
              description={t("autonomy.terminal.description")}
              checked={terminalChecked}
              disabled={!terminalAvailable}
              tone={terminalChecked ? "warning" : "accent"}
              onCheckedChange={(checked) => {
                setResetFlash(false);
                update((draft) => {
                  draft.autonomy.allow_terminal = checked;
                });
              }}
              footnote={
                terminalAvailable ? undefined : (
                  <span className="inline-flex items-center gap-1.5">
                    <ShieldAlert aria-hidden="true" className="size-3.5" />
                    {t("autonomy.terminal.locked")}
                  </span>
                )
              }
            />
            {terminalChecked ? (
              <Notice tone="warning" icon={TriangleAlert} className="mt-3">
                {t("autonomy.terminal.warning")}
              </Notice>
            ) : null}
          </div>

          <div className="py-4 last:pb-0">
            <ToggleRow
              className="py-0"
              title={t("autonomy.payments.title")}
              description={t("autonomy.payments.description")}
              checked={paymentsChecked}
              disabled={!paymentsAvailable}
              tone="danger"
              onCheckedChange={(checked) => {
                setResetFlash(false);
                update((draft) => {
                  draft.autonomy.allow_payments = checked;
                });
              }}
              footnote={
                paymentsAvailable ? undefined : (
                  <span className="inline-flex items-center gap-1.5">
                    <ShieldAlert aria-hidden="true" className="size-3.5" />
                    {t("autonomy.payments.locked")}
                  </span>
                )
              }
            />
            {paymentsChecked ? (
              <Notice tone="danger" icon={TriangleAlert} title={t("autonomy.payments.title")} className="mt-3">
                {t("autonomy.payments.warning")}
              </Notice>
            ) : null}
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={StickyNote}
        title={t("autonomy.notes.title")}
        description={t("autonomy.notes.description")}
      >
        <form
          className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.6fr)_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault();
            addNote();
          }}
        >
          <Field label={t("autonomy.notes.appLabel")} htmlFor={appInputId}>
            <Input
              id={appInputId}
              value={appName}
              placeholder={t("autonomy.notes.appPlaceholder")}
              onChange={(event) => {
                setAppName(event.target.value);
                if (noteError) setNoteError(null);
              }}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
          <Field label={t("autonomy.notes.noteLabel")} htmlFor={noteInputId}>
            <Input
              id={noteInputId}
              value={noteText}
              placeholder={t("autonomy.notes.notePlaceholder")}
              onChange={(event) => {
                setNoteText(event.target.value);
                if (noteError) setNoteError(null);
              }}
              autoComplete="off"
            />
          </Field>
          <Button type="submit" variant="secondary" size="md" className="sm:mb-0">
            <Plus aria-hidden="true" />
            {t("autonomy.notes.add")}
          </Button>
        </form>
        <p className="mt-2 text-xs leading-relaxed text-muted">{t("autonomy.notes.replaces")}</p>
        {noteError ? (
          <p role="alert" className="mt-2 text-xs font-medium text-danger">
            {noteError}
          </p>
        ) : null}

        {entries.length === 0 ? (
          <div className="mt-4 flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-line-strong bg-raised/60 px-4 py-7 text-center">
            <StickyNote aria-hidden="true" className="size-5 text-faint" />
            <p className="text-[13px] text-muted">{t("autonomy.notes.empty")}</p>
          </div>
        ) : (
          <ul className="mt-4 divide-y divide-line rounded-xl border border-line bg-raised/50">
            {entries.map(({ app, note }) => (
              <li key={app} className="flex items-start justify-between gap-3 px-4 py-3">
                <div className="min-w-0">
                  <p className="text-sm font-medium text-primary">{app}</p>
                  <p className="mt-0.5 break-words text-[13px] leading-relaxed text-muted">
                    {note}
                  </p>
                </div>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("autonomy.notes.remove", { app })}
                  title={t("autonomy.notes.remove", { app })}
                  onClick={() => removeNote(app)}
                  className="text-muted hover:bg-danger-bg hover:text-danger"
                >
                  <Trash2 aria-hidden="true" />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </SettingsCard>

      <SettingsCard
        icon={History}
        title={t("autonomy.audit.title")}
        description={t("autonomy.audit.description")}
        action={
          <Button
            variant="ghost"
            size="sm"
            onClick={() => void loadAudit()}
            disabled={auditLoading}
          >
            <RefreshCw aria-hidden="true" className={cn(auditLoading && "pilot-anim-spin")} />
            {t("autonomy.audit.refresh")}
          </Button>
        }
      >
        {auditError ? (
          <Notice tone="danger" icon={TriangleAlert} title={t("autonomy.audit.loadError")}>
            <p className="font-mono text-xs">{auditError}</p>
          </Notice>
        ) : auditEntries && auditEntries.length > 0 ? (
          <ul className="pilot-code pilot-scroll max-h-64 space-y-1 overflow-auto rounded-xl p-3 font-mono text-xs leading-relaxed text-secondary">
            {auditEntries.map((entry, index) => (
              <li key={`${index}-${entry}`} className="break-words">
                {entry}
              </li>
            ))}
          </ul>
        ) : (
          <div className="flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-line-strong bg-raised/60 px-4 py-8 text-center">
            <History aria-hidden="true" className="size-5 text-faint" />
            <p className="text-sm font-medium text-secondary">{t("autonomy.audit.empty")}</p>
            <p className="max-w-[46ch] text-xs leading-relaxed text-muted">
              {t("autonomy.audit.emptyHint")}
            </p>
          </div>
        )}
      </SettingsCard>

      <SettingsCard
        icon={RotateCcw}
        title={t("autonomy.reset.title")}
        description={t("autonomy.reset.description")}
        action={
          <Button variant="danger-soft" size="sm" onClick={resetAutonomy}>
            <RotateCcw aria-hidden="true" />
            {t("autonomy.reset.button")}
          </Button>
        }
      >
        {resetFlash ? (
          <p role="status" className="flex items-center gap-2 text-[13px] font-medium text-success">
            <CheckCircle2 aria-hidden="true" className="size-4" />
            {t("autonomy.reset.done")}
          </p>
        ) : null}
      </SettingsCard>
    </div>
  );
}
