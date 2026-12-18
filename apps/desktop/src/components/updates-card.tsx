import { useCallback, useEffect, useRef, useState } from "react";
import {
  CheckCircle2,
  Download,
  ExternalLink,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  TriangleAlert,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { APP_VERSION, RELEASES_URL, type UpdateCheckResult } from "../lib/types";
import { cn } from "../lib/cn";
import { Badge, Button, Notice, SettingsCard } from "./ui";

type CheckPhase = "idle" | "checking" | "result" | "error";
type InstallPhase = "idle" | "installing" | "done" | "error";

export interface UpdatesCardProps {
  /** Set (non-null) by the shell when the tray asks for an update check. */
  pendingCheckId?: number | null;
  /** Called after the pending check has been kicked off (clears the request). */
  onCheckHandled?: () => void;
  currentVersion?: string;
  className?: string;
}

export function UpdatesCard({
  pendingCheckId = null,
  onCheckHandled,
  currentVersion = APP_VERSION,
  className,
}: UpdatesCardProps) {
  const { t } = useI18n();
  const [phase, setPhase] = useState<CheckPhase>("idle");
  const [result, setResult] = useState<UpdateCheckResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [installPhase, setInstallPhase] = useState<InstallPhase>("idle");
  const [installMessage, setInstallMessage] = useState<string | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const busyRef = useRef(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const runCheck = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setPhase("checking");
    setError(null);
    setInstallPhase("idle");
    setInstallMessage(null);
    setInstallError(null);
    try {
      const next = await backend.checkUpdate();
      if (!mounted.current) return;
      setResult(next);
      setPhase("result");
    } catch (err) {
      if (!mounted.current) return;
      setError(errorMessage(err));
      setPhase("error");
    } finally {
      busyRef.current = false;
    }
  }, []);

  useEffect(() => {
    if (pendingCheckId !== null) {
      void runCheck();
      onCheckHandled?.();
    }
  }, [pendingCheckId, onCheckHandled, runCheck]);

  const runInstall = useCallback(async () => {
    if (installPhase === "installing") return;
    setInstallPhase("installing");
    setInstallError(null);
    setInstallMessage(null);
    try {
      const message = await backend.installUpdate();
      if (!mounted.current) return;
      setInstallMessage(message);
      setInstallPhase("done");
    } catch (err) {
      if (!mounted.current) return;
      setInstallError(errorMessage(err));
      setInstallPhase("error");
    }
  }, [installPhase]);

  const openUrl = (url: string) => {
    void backend.openUrl(url).catch(() => undefined);
  };

  const checking = phase === "checking";
  const latest = result?.status === "available" ? (result.latest ?? result.release?.version) : undefined;
  const release = result?.status === "available" ? result.release : undefined;

  return (
    <SettingsCard
      icon={Sparkles}
      title={t("updates.title")}
      description={t("updates.description")}
      className={className}
      action={
        <Button
          variant="secondary"
          size="sm"
          onClick={() => void runCheck()}
          disabled={checking || installPhase === "installing"}
        >
          <RefreshCw aria-hidden="true" className={cn(checking && "pilot-anim-spin")} />
          {checking ? t("updates.checking") : t("updates.check")}
        </Button>
      }
    >
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-line bg-raised px-4 py-3">
        <div className="flex items-center gap-2.5">
          <span className="text-[13px] text-muted">{t("updates.currentVersion")}</span>
          <span className="font-mono text-sm font-semibold text-primary">v{currentVersion}</span>
          <Badge variant="accent">{t("app.beta")}</Badge>
        </div>
        <Button variant="link" size="sm" onClick={() => openUrl(RELEASES_URL)}>
          {t("updates.github")}
          <ExternalLink aria-hidden="true" className="size-3.5" />
        </Button>
      </div>

      <div className="mt-4 space-y-3" aria-live="polite">
        {phase === "idle" ? (
          <p className="text-[13px] leading-relaxed text-muted">{t("updates.idle")}</p>
        ) : null}

        {phase === "checking" ? (
          <div className="flex items-center gap-2.5 text-[13px] text-secondary">
            <RefreshCw aria-hidden="true" className="size-4 pilot-anim-spin text-accent" />
            <span>{t("updates.checking")}</span>
          </div>
        ) : null}

        {phase === "error" ? (
          <Notice tone="danger" icon={TriangleAlert} title={t("updates.error.title")}>
            <p>{t("updates.error.description")}</p>
            {error ? <p className="mt-1 font-mono text-xs opacity-80">{error}</p> : null}
            <div className="mt-2.5">
              <Button variant="secondary" size="sm" onClick={() => void runCheck()}>
                <RefreshCw aria-hidden="true" />
                {t("updates.check")}
              </Button>
            </div>
          </Notice>
        ) : null}

        {phase === "result" && result ? (
          <>
            {result.status === "up_to_date" ? (
              <Notice tone="success" icon={CheckCircle2} title={t("updates.upToDate.title")}>
                <p>
                  {result.latest
                    ? t("updates.upToDate.description", { latest: result.latest })
                    : t("updates.upToDate.descriptionNoLatest")}
                </p>
              </Notice>
            ) : null}

            {result.status === "no_releases" ? (
              <Notice tone="neutral" icon={Sparkles} title={t("updates.noReleases.title")}>
                <p>{t("updates.noReleases.description")}</p>
              </Notice>
            ) : null}

            {result.status === "available" ? (
              <div className="rounded-xl border border-accent-border bg-accent-soft/60 p-4">
                <div className="flex items-start gap-3">
                  <span
                    aria-hidden="true"
                    className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-lg bg-accent text-on-accent"
                  >
                    <Sparkles className="size-4" />
                  </span>
                  <div className="min-w-0 flex-1">
                    <p className="text-sm font-semibold text-primary">
                      {t("updates.available.title", { version: latest ?? "" })}
                    </p>
                    <p className="mt-0.5 text-[13px] text-secondary">
                      {t("updates.available.description")}
                    </p>
                    {release?.name && release.name !== `Pilot ${latest}` ? (
                      <p className="mt-1 text-xs text-muted">{release.name}</p>
                    ) : null}
                  </div>
                </div>

                {release?.notes ? (
                  <div className="mt-4">
                    <p className="mb-1.5 text-xs font-semibold uppercase tracking-[0.08em] text-muted">
                      {t("updates.available.releaseNotes")}
                    </p>
                    <pre className="pilot-code pilot-scroll max-h-44 overflow-auto whitespace-pre-wrap rounded-lg p-3 font-sans text-[13px] leading-relaxed text-secondary">
                      {release.notes}
                    </pre>
                  </div>
                ) : null}

                <div className="mt-4 flex flex-wrap items-center gap-2">
                  <Button
                    variant="primary"
                    size="md"
                    onClick={() => void runInstall()}
                    disabled={installPhase === "installing" || installPhase === "done"}
                  >
                    {installPhase === "installing" ? (
                      <RefreshCw aria-hidden="true" className="pilot-anim-spin" />
                    ) : (
                      <Download aria-hidden="true" />
                    )}
                    {installPhase === "installing"
                      ? t("updates.available.installing")
                      : t("updates.available.install")}
                  </Button>
                  {release?.html_url ? (
                    <Button variant="ghost" size="sm" onClick={() => openUrl(release.html_url)}>
                      {t("updates.available.viewRelease")}
                      <ExternalLink aria-hidden="true" className="size-3.5" />
                    </Button>
                  ) : null}
                </div>

                <div className="mt-3 flex flex-wrap items-center gap-2 text-xs text-muted">
                  <span className="inline-flex items-center gap-1.5">
                    <ShieldCheck aria-hidden="true" className="size-3.5 text-success" />
                    {t("updates.checksum")}
                  </span>
                  {release?.installer_name ? (
                    <span className="font-mono">
                      {t("updates.available.installer", { name: release.installer_name })}
                    </span>
                  ) : null}
                </div>

                <div className="mt-3 space-y-2" aria-live="polite">
                  {installPhase === "done" ? (
                    <Notice tone="success" icon={CheckCircle2}>
                      <p>{t("updates.available.installSuccess")}</p>
                      {installMessage ? (
                        <p className="mt-1 font-mono text-xs opacity-80">{installMessage}</p>
                      ) : null}
                    </Notice>
                  ) : null}
                  {installPhase === "error" ? (
                    <Notice tone="danger" icon={TriangleAlert} title={t("updates.installError")}>
                      {installError ? (
                        <p className="font-mono text-xs opacity-90">{installError}</p>
                      ) : null}
                    </Notice>
                  ) : null}
                </div>
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </SettingsCard>
  );
}
