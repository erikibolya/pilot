import { useCallback, useEffect, useRef, useState } from "react";
import {
  Bug,
  Check,
  Copy,
  FileText,
  FolderOpen,
  RefreshCw,
  TriangleAlert,
} from "lucide-react";
import { backend, copyText, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { cn } from "../lib/cn";
import type { DebugTraceInfo } from "../lib/types";
import {
  Badge,
  Button,
  Notice,
  SettingsCard,
  Slider,
  ToggleRow,
  type BadgeVariant,
} from "../components/ui";
import type { PageProps } from "./general";

function outcomeVariant(outcome: string): BadgeVariant {
  switch (outcome) {
    case "done":
      return "success";
    case "error":
    case "failed":
      return "danger";
    case "cancelled":
    case "stopped":
    case "aborted":
      return "warning";
    default:
      return "neutral";
  }
}

function formatTimestamp(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "—";
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return String(ms);
  }
}

export function DebugPage({ config, update }: PageProps) {
  const { t } = useI18n();
  const [traces, setTraces] = useState<DebugTraceInfo[] | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [note, setNote] = useState("");
  const [report, setReport] = useState<string | null>(null);
  const [reportLoading, setReportLoading] = useState(false);
  const [reportError, setReportError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [folderPath, setFolderPath] = useState<string | null>(null);
  const [folderError, setFolderError] = useState<string | null>(null);
  const latestIdRef = useRef<string | null>(null);

  const loadReport = useCallback(async (traceId: string | null, noteText: string) => {
    if (!traceId) {
      setReport(null);
      return;
    }
    setReportLoading(true);
    setReportError(null);
    setCopied(false);
    try {
      const text = await backend.getDebugReport(traceId, noteText);
      setReport(text);
    } catch (err) {
      setReportError(`${t("debug.traces.reportError")} ${errorMessage(err)}`);
      setReport(null);
    } finally {
      setReportLoading(false);
    }
  }, [t]);

  const refresh = useCallback(async () => {
    setListError(null);
    try {
      const list = await backend.listDebugTraces();
      setTraces(list);
      const newestId = list[0]?.id ?? null;
      const previousLatest = latestIdRef.current;
      latestIdRef.current = newestId;
      setSelectedId((current) => {
        if (!current) return newestId;
        // Follow the newest trace unless the user explicitly picked an older one.
        if (current === previousLatest) return newestId;
        if (!list.some((trace) => trace.id === current)) return newestId;
        return current;
      });
    } catch (err) {
      setListError(`${t("debug.traces.loadError")} ${errorMessage(err)}`);
      setTraces([]);
    }
  }, [t]);

  useEffect(() => {
    void refresh();
    // Keep the list and the selected latest trace fresh when a new task
    // finishes while this page stays open (or when returning to Settings).
    const timer = window.setInterval(() => {
      void refresh();
    }, 2500);
    const onFocus = () => {
      void refresh();
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [refresh]);

  useEffect(() => {
    if (selectedId) {
      void loadReport(selectedId, "");
    } else {
      setReport(null);
    }
    // Only reload the preview when the selected trace changes; the note is
    // applied when the user clicks "Build report" or "Copy report".
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedId, loadReport]);

  const selectTrace = (traceId: string) => {
    setSelectedId(traceId);
    setNote("");
    void loadReport(traceId, "");
  };

  const buildReport = async () => {
    if (!selectedId) return;
    await loadReport(selectedId, note);
  };

  const copyReport = async () => {
    if (!selectedId) return;
    setReportError(null);
    setCopied(false);
    try {
      const text = await backend.getDebugReport(selectedId, note);
      setReport(text);
      const ok = await copyText(text);
      if (ok) {
        setCopied(true);
      } else {
        setReportError(t("debug.traces.copyError"));
      }
    } catch (err) {
      setReportError(`${t("debug.traces.copyError")} ${errorMessage(err)}`);
    }
  };

  const openFolder = async () => {
    setFolderError(null);
    try {
      const path = await backend.openDebugFolder();
      setFolderPath(path);
    } catch (err) {
      setFolderError(errorMessage(err));
    }
  };

  const debug = config.debug;
  const maxTraces = debug.max_traces;

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={Bug}
        title={t("debug.tracing.title")}
        description={t("debug.tracing.description")}
      >
        <div className="divide-y divide-line">
          <ToggleRow
            title={t("debug.tracing.enabled.title")}
            description={t("debug.tracing.enabled.description")}
            checked={debug.enabled}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.debug.enabled = checked;
              })
            }
          />
          <ToggleRow
            title={t("debug.tracing.screenshots.title")}
            description={t("debug.tracing.screenshots.description")}
            checked={debug.save_screenshots}
            disabled={!debug.enabled}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.debug.save_screenshots = checked;
              })
            }
          />
          <div className="py-3.5 last:pb-0">
            <div className="flex items-center justify-between gap-3">
              <label
                htmlFor="debug-max-traces"
                className={cn("text-sm font-medium", debug.enabled ? "text-primary" : "text-muted")}
              >
                {t("debug.tracing.keep.title")}
              </label>
              <span className="rounded-full border border-line-strong bg-raised px-2.5 py-0.5 font-mono text-xs text-secondary">
                {t("debug.tracing.keep.value", { value: maxTraces })}
              </span>
            </div>
            <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
              {t("debug.tracing.keep.description")}
            </p>
            <div className="mt-2.5 max-w-md">
              <Slider
                id="debug-max-traces"
                aria-label={t("debug.tracing.keep.title")}
                min={1}
                max={100}
                step={1}
                value={maxTraces}
                disabled={!debug.enabled}
                onChange={(next) =>
                  update((draft) => {
                    draft.debug.max_traces = Math.round(next);
                  })
                }
              />
              <div className="mt-0.5 flex justify-between font-mono text-[11px] text-faint">
                <span>1</span>
                <span>100</span>
              </div>
            </div>
          </div>
        </div>

        <div className="mt-4">
          <Notice tone="warning" icon={TriangleAlert} title={t("debug.tracing.privacyTitle")}>
            {t("debug.tracing.privacy")}
          </Notice>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={FileText}
        title={t("debug.traces.title")}
        description={t("debug.traces.description")}
        action={
          <>
            <Button variant="secondary" size="sm" onClick={() => void refresh()}>
              <RefreshCw aria-hidden="true" />
              {t("debug.traces.refresh")}
            </Button>
            <Button variant="secondary" size="sm" onClick={() => void openFolder()}>
              <FolderOpen aria-hidden="true" />
              {t("debug.traces.openFolder")}
            </Button>
          </>
        }
      >
        {listError ? (
          <div className="mb-3">
            <Notice tone="danger" icon={TriangleAlert}>
              <span className="break-words">{listError}</span>
            </Notice>
          </div>
        ) : null}
        {folderPath ? (
          <div className="mb-3">
            <Notice tone="success" icon={FolderOpen}>
              <span className="break-all">{t("debug.traces.folderOpened", { path: folderPath })}</span>
            </Notice>
          </div>
        ) : null}
        {folderError ? (
          <div className="mb-3">
            <Notice tone="danger" icon={TriangleAlert}>
              <span className="break-words">{folderError}</span>
            </Notice>
          </div>
        ) : null}

        {traces === null ? null : traces.length === 0 ? (
          <Notice tone="info" icon={FileText}>
            {t("debug.traces.empty")}
          </Notice>
        ) : (
          <div className="space-y-4">
            <div className="space-y-2" aria-label={t("debug.traces.title")}>
              {traces.map((trace) => {
                const selected = trace.id === selectedId;
                return (
                  <button
                    key={trace.id}
                    type="button"
                    aria-pressed={selected}
                    onClick={() => selectTrace(trace.id)}
                    className={cn(
                      "w-full rounded-xl border px-3.5 py-3 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
                      selected
                        ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                        : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                    )}
                  >
                    <span className="flex flex-wrap items-center justify-between gap-2">
                      <span className="min-w-0 break-words text-sm font-semibold text-primary">
                        {trace.instruction || t("debug.traces.instructionEmpty")}
                      </span>
                      <Badge variant={outcomeVariant(trace.outcome)}>{trace.outcome}</Badge>
                    </span>
                    <span className="mt-1 block text-xs text-muted">
                      {formatTimestamp(trace.created_at_ms)} · {t("debug.traces.events")}:{" "}
                      {trace.event_count} · {t("debug.traces.screenshots")}:{" "}
                      {trace.screenshots.length}
                    </span>
                    {trace.summary ? (
                      <span className="mt-1 block break-words text-xs text-secondary">
                        {trace.summary}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>

            {selectedId ? (
              <div className="space-y-3 border-t border-line pt-4">
                <div>
                  <label
                    htmlFor="debug-note"
                    className="text-[13px] font-medium text-secondary"
                  >
                    {t("debug.traces.note.label")}
                  </label>
                  <textarea
                    id="debug-note"
                    value={note}
                    onChange={(event) => setNote(event.target.value)}
                    placeholder={t("debug.traces.note.placeholder")}
                    rows={2}
                    className="mt-1.5 w-full resize-y rounded-xl border border-line-strong bg-raised px-3 py-2 text-sm text-primary placeholder:text-faint focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                  />
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void buildReport()}
                    disabled={reportLoading}
                  >
                    <FileText aria-hidden="true" />
                    {reportLoading ? t("debug.traces.building") : t("debug.traces.build")}
                  </Button>
                  <Button variant="primary" size="sm" onClick={() => void copyReport()}>
                    {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                    {copied ? t("debug.traces.copied") : t("debug.traces.copy")}
                  </Button>
                </div>
                {reportError ? (
                  <Notice tone="danger" icon={TriangleAlert}>
                    <span className="break-words">{reportError}</span>
                  </Notice>
                ) : null}
                <div>
                  <p className="mb-1.5 text-[13px] font-medium text-secondary">
                    {t("debug.traces.reportTitle")}
                  </p>
                  <pre
                    data-testid="debug-report"
                    className="pilot-scroll max-h-[420px] overflow-auto whitespace-pre-wrap break-words rounded-xl border border-line-strong bg-surface/80 p-3.5 font-mono text-[11.5px] leading-relaxed text-secondary select-text"
                  >
                    {report ?? t("debug.traces.emptyReport")}
                  </pre>
                </div>
              </div>
            ) : (
              <p className="text-xs text-muted">{t("debug.traces.noneSelected")}</p>
            )}
          </div>
        )}
      </SettingsCard>
    </div>
  );
}
