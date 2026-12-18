import { useId, useRef, useState } from "react";
import {
  ArrowRight,
  BookOpen,
  Cloud,
  EyeOff,
  KeyRound,
  Loader2,
  Monitor,
  Pause,
  ShieldAlert,
  TriangleAlert,
  type LucideIcon,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n, type TranslationKey } from "../i18n";
import { README_URL, type AppLanguage } from "../lib/types";
import { cn } from "../lib/cn";
import { PilotMark } from "./pilot-mark";
import { Button } from "./ui";

export interface OnboardingOverlayProps {
  language: AppLanguage;
  onLanguageChange: (language: AppLanguage) => void;
  /** Saves consent and arms the runtime (set_listening(true)). May reject. */
  onAccept: () => Promise<void>;
  /** Saves consent without arming the runtime. May reject. */
  onKeepPaused: () => Promise<void>;
}

type OnboardingAction = "accept" | "paused";

const PRIVACY_POINTS: {
  id: string;
  icon: LucideIcon;
  title: TranslationKey;
  body: TranslationKey;
}[] = [
  { id: "data", icon: Monitor, title: "onboarding.points.data.title", body: "onboarding.points.data.body" },
  { id: "cloud", icon: Cloud, title: "onboarding.points.cloud.title", body: "onboarding.points.cloud.body" },
  { id: "keys", icon: KeyRound, title: "onboarding.points.keys.title", body: "onboarding.points.keys.body" },
  {
    id: "telemetry",
    icon: EyeOff,
    title: "onboarding.points.telemetry.title",
    body: "onboarding.points.telemetry.body",
  },
  { id: "stop", icon: ShieldAlert, title: "onboarding.points.stop.title", body: "onboarding.points.stop.body" },
];

/**
 * Full-screen first-run consent gate. Rendered over the settings shell until
 * the user explicitly agrees or chooses to keep Pilot paused. The shell behind
 * it is inert/aria-hidden and pointer events are disabled while this is open.
 */
export function OnboardingOverlay({
  language,
  onLanguageChange,
  onAccept,
  onKeepPaused,
}: OnboardingOverlayProps) {
  const { t } = useI18n();
  const titleId = useId();
  const descriptionId = useId();
  const [busy, setBusy] = useState<OnboardingAction | null>(null);
  const busyRef = useRef(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (action: OnboardingAction) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(action);
    setError(null);
    try {
      if (action === "accept") await onAccept();
      else await onKeepPaused();
    } catch (err) {
      setError(`${t("onboarding.error")} ${errorMessage(err)}`);
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  const openReadme = async () => {
    setError(null);
    try {
      await backend.openUrl(README_URL);
    } catch (err) {
      setError(`${t("onboarding.readmeError")} ${errorMessage(err)}`);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      data-testid="onboarding-overlay"
      data-theme="dark"
      className="pilot-onboarding-backdrop fixed inset-0 z-50 flex items-start justify-center overflow-y-auto p-4 sm:items-center sm:p-6"
    >
      <div className="pilot-onboarding-card pilot-anim-in relative my-auto w-full max-w-3xl overflow-hidden rounded-3xl text-primary">
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 top-0 h-44 bg-[radial-gradient(70%_120%_at_50%_0%,rgb(var(--pilot-accent-rgb)/0.22),transparent_72%)]"
        />

        <div className="relative p-6 sm:p-8">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="flex min-w-0 items-center gap-3.5">
              <PilotMark className="size-12" />
              <div className="min-w-0">
                <p className="text-[11px] font-semibold uppercase tracking-[0.14em] text-accent">
                  {t("onboarding.eyebrow")}
                </p>
                <h1
                  id={titleId}
                  className="mt-0.5 text-2xl font-semibold tracking-[-0.03em] text-primary sm:text-[28px]"
                >
                  {t("onboarding.title")}
                </h1>
              </div>
            </div>

            <div
              role="group"
              aria-label={t("onboarding.languageLabel")}
              className="inline-flex items-center gap-1 rounded-xl border border-line-strong bg-input p-1"
            >
              {(
                [
                  { value: "en", label: t("onboarding.languageEn") },
                  { value: "cs", label: t("onboarding.languageCs") },
                ] as { value: AppLanguage; label: string }[]
              ).map((option) => {
                const active = language === option.value;
                return (
                  <button
                    key={option.value}
                    type="button"
                    aria-pressed={active}
                    disabled={busy !== null}
                    onClick={() => onLanguageChange(option.value)}
                    className={cn(
                      "inline-flex h-7 items-center rounded-lg px-2.5 text-xs font-semibold transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus disabled:opacity-50",
                      active
                        ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                        : "text-muted hover:bg-hover hover:text-primary",
                    )}
                  >
                    {option.label}
                  </button>
                );
              })}
            </div>
          </div>

          <p
            id={descriptionId}
            className="mt-4 max-w-[68ch] text-sm leading-relaxed text-secondary"
          >
            {t("onboarding.lead")}
          </p>

          <ul className="mt-5 grid gap-3 sm:grid-cols-2">
            {PRIVACY_POINTS.map((point, index) => {
              const Icon = point.icon;
              const wide = index === PRIVACY_POINTS.length - 1;
              return (
                <li
                  key={point.id}
                  className={cn(
                    "rounded-2xl border border-line bg-raised/75 p-4",
                    wide && "sm:col-span-2",
                  )}
                >
                  <div className="flex items-start gap-3">
                    <span
                      aria-hidden="true"
                      className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-lg border border-accent-border bg-accent-soft text-accent"
                    >
                      <Icon className="size-4" />
                    </span>
                    <div className="min-w-0">
                      <p className="text-[13px] font-semibold text-primary">{t(point.title)}</p>
                      <p className="mt-1 text-xs leading-relaxed text-muted">{t(point.body)}</p>
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>

          {error ? (
            <div
              role="alert"
              className="mt-5 flex items-start gap-2.5 rounded-xl border border-danger-border bg-danger-bg px-4 py-3 text-[13px] leading-relaxed text-danger"
            >
              <TriangleAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
              <p className="min-w-0 break-words">{error}</p>
            </div>
          ) : null}

          <div className="mt-6 flex flex-col-reverse gap-4 border-t border-line pt-5 sm:flex-row sm:items-center sm:justify-between">
            <a
              href={README_URL}
              onClick={(event) => {
                event.preventDefault();
                if (busy === null) void openReadme();
              }}
              className="inline-flex items-center gap-1.5 self-start rounded-md text-[13px] font-medium text-accent underline-offset-4 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus sm:self-auto"
            >
              <BookOpen aria-hidden="true" className="size-4" />
              {t("onboarding.readme")}
            </a>

            <div className="flex flex-col gap-2.5 sm:flex-row sm:items-center sm:justify-end">
              <Button
                variant="secondary"
                size="lg"
                onClick={() => void run("paused")}
                disabled={busy !== null}
                aria-busy={busy === "paused" ? true : undefined}
              >
                {busy === "paused" ? (
                  <Loader2 aria-hidden="true" className="pilot-anim-spin" />
                ) : (
                  <Pause aria-hidden="true" />
                )}
                {t("onboarding.keepPaused")}
              </Button>
              <Button
                variant="primary"
                size="lg"
                autoFocus
                onClick={() => void run("accept")}
                disabled={busy !== null}
                aria-busy={busy === "accept" ? true : undefined}
              >
                {busy === "accept" ? (
                  <Loader2 aria-hidden="true" className="pilot-anim-spin" />
                ) : (
                  <ArrowRight aria-hidden="true" />
                )}
                {t("onboarding.accept")}
              </Button>
            </div>
          </div>

          <div className="mt-4 flex flex-col gap-1 text-xs leading-relaxed text-muted sm:flex-row sm:items-center sm:justify-between">
            <p>{t("onboarding.keepPausedHint")}</p>
            <p>{t("onboarding.footnote")}</p>
          </div>
        </div>
      </div>
    </div>
  );
}
