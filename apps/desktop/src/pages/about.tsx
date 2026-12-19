import { useCallback, useEffect, useState } from "react";
import {
  BookOpen,
  ExternalLink,
  FolderOpen,
  Info,
  RefreshCw,
  Stethoscope,
  TriangleAlert,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { cn } from "../lib/cn";
import { README_URL, RELEASES_URL, type AppInfo } from "../lib/types";
import { PilotMark } from "../components/pilot-mark";
import { UpdatesCard } from "../components/updates-card";
import {
  Badge,
  Button,
  Card,
  InfoRow,
  Notice,
  SettingsCard,
} from "../components/ui";
import type { PageProps } from "./general";

export interface AboutPageProps extends PageProps {
  appInfo: AppInfo | null;
  currentVersion: string;
}

export function AboutPage({ config, appInfo, currentVersion }: AboutPageProps) {
  const { t } = useI18n();
  const [lines, setLines] = useState<string[] | null>(null);
  const [diagLoading, setDiagLoading] = useState(false);
  const [diagError, setDiagError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const runDiagnostics = useCallback(async () => {
    setDiagLoading(true);
    setDiagError(null);
    try {
      const result = await backend.diagnostics();
      setLines(Array.isArray(result) ? result.filter((line) => typeof line === "string") : []);
    } catch (err) {
      setDiagError(errorMessage(err));
      setLines(null);
    } finally {
      setDiagLoading(false);
    }
  }, []);

  useEffect(() => {
    void runDiagnostics();
  }, [runDiagnostics]);

  const runAction = async (action: () => Promise<void>) => {
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(`${t("about.paths.openError")} ${errorMessage(err)}`);
    }
  };

  return (
    <div className="space-y-5">
      <Card className="pilot-main-glow relative overflow-hidden">
        <div className="flex flex-col gap-4 sm:flex-row sm:items-start">
          <PilotMark className="size-14" />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-xl font-semibold tracking-[-0.02em] text-primary">
                {t("app.name")}
              </h2>
              <Badge variant="accent">{t("app.beta")}</Badge>
              <Badge variant="neutral" className="font-mono">
                {t("app.version", { version: currentVersion })}
              </Badge>
            </div>
            <p className="mt-1.5 max-w-[62ch] text-[13px] leading-relaxed text-secondary">
              {t("about.hero.description")}
            </p>
            <p className="mt-2 text-xs text-muted">{t("about.hero.build")}</p>
          </div>
        </div>
      </Card>

      <SettingsCard
        icon={Info}
        title={t("about.paths.title")}
        description={t("about.paths.description")}
      >
        <dl className="divide-y divide-line">
          <InfoRow label={t("about.paths.version")}>
            <span className="font-mono">v{currentVersion}</span>
            <span className="ml-2 text-muted">
              {config.general.language === "cs" ? "Čeština" : "English"}
            </span>
          </InfoRow>
          <InfoRow label={t("about.paths.configPath")} mono>
            {appInfo?.config_path || "—"}
          </InfoRow>
          <InfoRow label={t("about.paths.dataDir")} mono>
            {appInfo?.data_dir || "—"}
          </InfoRow>
          <InfoRow label={t("about.paths.platform")}>{appInfo?.platform || "—"}</InfoRow>
        </dl>

        <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-line pt-4">
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void runAction(() => backend.openConfigFolder())}
          >
            <FolderOpen aria-hidden="true" />
            {t("about.paths.openConfigFolder")}
          </Button>
          <Button variant="secondary" size="sm" onClick={() => void runAction(() => backend.openUrl(README_URL))}>
            <BookOpen aria-hidden="true" />
            {t("about.paths.openReadme")}
          </Button>
        </div>

        {actionError ? (
          <div className="mt-3">
            <Notice tone="danger" icon={TriangleAlert}>
              <span className="break-words">{actionError}</span>
            </Notice>
          </div>
        ) : null}
      </SettingsCard>

      <SettingsCard
        icon={Stethoscope}
        title={t("about.diagnostics.title")}
        description={t("about.diagnostics.description")}
        action={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void runDiagnostics()}
            disabled={diagLoading}
          >
            <RefreshCw aria-hidden="true" className={cn(diagLoading && "pilot-anim-spin")} />
            {diagLoading ? t("about.diagnostics.running") : t("about.diagnostics.run")}
          </Button>
        }
      >
        <div aria-live="polite">
          {diagError ? (
            <Notice tone="danger" icon={TriangleAlert} title={t("about.diagnostics.error")}>
              <p className="break-words font-mono text-xs">{diagError}</p>
            </Notice>
          ) : diagLoading && !lines ? (
            <div className="space-y-2" aria-hidden="true">
              {[0, 1, 2, 3].map((row) => (
                <div
                  key={row}
                  className="h-3.5 animate-pulse rounded-full bg-raised"
                  style={{ width: `${72 - row * 9}%` }}
                />
              ))}
            </div>
          ) : lines && lines.length > 0 ? (
            <ul
              data-testid="diagnostics-lines"
              className="pilot-code pilot-scroll max-h-72 space-y-1.5 overflow-auto rounded-xl p-4 font-mono text-[12.5px] leading-relaxed text-secondary"
            >
              {lines.map((line, index) => (
                <li key={`${index}-${line}`} className="flex items-start gap-2.5">
                  <span
                    aria-hidden="true"
                    className="mt-[7px] size-1.5 shrink-0 rounded-full bg-accent"
                  />
                  <span className="min-w-0 break-words">{line}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-[13px] text-muted">{t("about.diagnostics.empty")}</p>
          )}
        </div>
      </SettingsCard>

      <UpdatesCard currentVersion={currentVersion} />

      <SettingsCard
        icon={ExternalLink}
        title={t("about.links.title")}
        description={t("about.links.description")}
      >
        <div role="group" className="flex flex-wrap items-center gap-2" aria-label={t("about.links.linksLabel")}>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void runAction(() => backend.openUrl(RELEASES_URL))}
          >
            <ExternalLink aria-hidden="true" />
            {t("about.links.github")}
          </Button>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void runAction(() => backend.openUrl(README_URL))}
          >
            <BookOpen aria-hidden="true" />
            {t("about.links.readme")}
          </Button>
        </div>
      </SettingsCard>
    </div>
  );
}
