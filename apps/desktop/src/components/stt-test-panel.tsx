import {
  Activity,
  CheckCircle2,
  Loader2,
  Mic,
  Square,
  TriangleAlert,
} from "lucide-react";
import { translateDynamic, useI18n, type TranslationKey } from "../i18n";
import { cn } from "../lib/cn";
import type { SttTestSnapshot } from "../lib/types";
import { Badge } from "./ui";

function seconds(ms: number, digits: number): string {
  return (ms / 1000).toFixed(digits);
}

function cancelMessageKey(reason: string): TranslationKey {
  switch (reason) {
    case "before_speech":
      return "voice.test.cancelBeforeSpeech";
    case "listening_changed":
      return "voice.test.cancelListeningChanged";
    case "consent":
      return "voice.test.cancelConsent";
    default:
      return "voice.test.cancelled";
  }
}

/** Live panel for Settings → Voice speech-recognition test. */
export function SttTestPanel({ snapshot }: { snapshot: SttTestSnapshot }) {
  const { t, language } = useI18n();
  const state = snapshot.state;

  if (state === "idle") {
    return <p className="text-xs leading-relaxed text-muted">{t("voice.test.hint")}</p>;
  }

  const engineLabel = snapshot.engine
    ? translateDynamic(language, `voice.engines.${snapshot.engine}.name`)
    : "";

  let title = "";
  let titleTone = "text-primary";
  let icon = <Activity className="size-4 shrink-0 text-accent" aria-hidden="true" />;
  switch (state) {
    case "preparing":
      title = t("voice.test.preparing");
      titleTone = "text-secondary";
      icon = <Loader2 className="size-4 shrink-0 pilot-anim-spin text-accent" aria-hidden="true" />;
      break;
    case "listening":
      title = t("voice.test.listening");
      icon = (
        <Mic
          className="size-4 shrink-0 pilot-anim-dot text-accent"
          aria-hidden="true"
        />
      );
      break;
    case "transcribing":
      title = t("voice.test.transcribing");
      titleTone = "text-secondary";
      icon = <Loader2 className="size-4 shrink-0 pilot-anim-spin text-accent" aria-hidden="true" />;
      break;
    case "done":
      title = t("voice.test.doneTitle");
      titleTone = "text-success";
      icon = <CheckCircle2 className="size-4 shrink-0 text-success" aria-hidden="true" />;
      break;
    case "error":
      title = t("voice.test.errorTitle");
      titleTone = "text-danger";
      icon = <TriangleAlert className="size-4 shrink-0 text-danger" aria-hidden="true" />;
      break;
    case "cancelled":
      title = t("voice.test.cancelledTitle");
      titleTone = "text-secondary";
      icon = <Square className="size-4 shrink-0 text-muted" aria-hidden="true" />;
      break;
    default:
      break;
  }

  const showModeBadge =
    state === "listening" || state === "transcribing" || state === "done";

  return (
    <div className="space-y-2.5">
      <div
        data-testid="stt-test-panel"
        data-state={state}
        className={cn(
          "rounded-xl border bg-raised/70 p-4",
          state === "error"
            ? "border-danger-border"
            : state === "done"
              ? "border-success-border/70"
              : "border-line-strong",
        )}
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            {icon}
            <span className={cn("text-sm font-semibold", titleTone)}>{title}</span>
            {state === "listening" ? (
              <span className="font-mono text-xs text-muted" data-testid="stt-test-timer">
                {seconds(snapshot.elapsed_ms, 1)} s
              </span>
            ) : null}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {engineLabel ? <Badge variant="neutral">{engineLabel}</Badge> : null}
            {showModeBadge ? (
              <Badge variant="outline">
                {t(snapshot.partials ? "voice.test.livePartials" : "voice.test.finalOnly")}
              </Badge>
            ) : null}
          </div>
        </div>

        <div className="mt-3">
          {state === "preparing" ? (
            <p className="text-xs leading-relaxed text-muted">{t("voice.test.preparingHint")}</p>
          ) : null}

          {state === "listening" ? (
            snapshot.partial ? (
              <p
                aria-live="polite"
                data-testid="stt-test-partial"
                className="select-text whitespace-pre-wrap text-[15px] font-medium leading-relaxed text-primary"
              >
                {snapshot.partial}
              </p>
            ) : (
              <p className="text-sm italic leading-relaxed text-muted">
                {t("voice.test.placeholder")}
              </p>
            )
          ) : null}

          {state === "transcribing" ? (
            <div className="space-y-2">
              {snapshot.partial ? (
                <p className="whitespace-pre-wrap text-[15px] leading-relaxed text-secondary">
                  {snapshot.partial}
                </p>
              ) : null}
              <p className="flex items-center gap-2 text-xs text-muted">
                <Loader2 className="size-3.5 pilot-anim-spin" aria-hidden="true" />
                {t("voice.test.finalizing")}
              </p>
            </div>
          ) : null}

          {state === "done" ? (
            <div className="space-y-2">
              <p
                data-testid="stt-test-final"
                className="select-text whitespace-pre-wrap text-[15px] font-medium leading-relaxed text-primary"
              >
                {snapshot.final_text}
              </p>
              {snapshot.latency_ms !== null ? (
                <p data-testid="stt-test-stats" className="font-mono text-xs text-muted">
                  {t("voice.test.stats", {
                    record: seconds(snapshot.record_ms, 1),
                    latency: seconds(snapshot.latency_ms, 2),
                  })}
                </p>
              ) : null}
            </div>
          ) : null}

          {state === "error" ? (
            <p
              role="alert"
              data-testid="stt-test-message"
              className="break-words text-[13px] leading-relaxed text-secondary"
            >
              {snapshot.detail ||
                t(snapshot.reason === "no_speech" ? "voice.test.noSpeech" : "voice.test.errorTitle")}
            </p>
          ) : null}

          {state === "cancelled" ? (
            <p data-testid="stt-test-message" className="text-[13px] leading-relaxed text-secondary">
              {t(cancelMessageKey(snapshot.reason))}
            </p>
          ) : null}
        </div>
      </div>
      <p className="text-xs leading-relaxed text-muted">{t("voice.test.hint")}</p>
    </div>
  );
}
