import { useEffect, useId, useRef, useState } from "react";
import {
  Check,
  Download,
  ExternalLink,
  Info,
  KeyRound,
  Plug,
  Puzzle,
  RefreshCw,
  Server,
  ShieldAlert,
  Terminal,
  Trash2,
  Wrench,
} from "lucide-react";
import { backend, copyText, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { SECRET_KEYS, type McpCatalogView } from "../lib/types";
import { cn } from "../lib/cn";
import { CopyButton } from "../components/copy-button";
import { NumberInput } from "../components/number-input";
import {
  Badge,
  Button,
  Field,
  Input,
  Notice,
  SettingsCard,
  ToggleRow,
} from "../components/ui";
import type { PageProps } from "./general";

type SnippetTab = "claude" | "codex" | "cursor";
type SnippetTransport = "stdio" | "http";

const SNIPPET_TABS: SnippetTab[] = ["claude", "codex", "cursor"];
const SNIPPET_TRANSPORTS: SnippetTransport[] = ["stdio", "http"];
const HTTP_TOKEN_PLACEHOLDER = "<token>";

const MCP_TOOLS = [
  "pilot_run_task",
  "pilot_task_status",
  "pilot_tasks",
  "pilot_stop",
  "pilot_health",
  "pilot_knowledge_search",
  "pilot_knowledge_add",
  "pilot_knowledge_delete",
  "pilot_knowledge_categories",
] as const;

function generateToken(): string {
  const bytes = new Uint8Array(24);
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    crypto.getRandomValues(bytes);
  } else {
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Math.floor(Math.random() * 256);
    }
  }
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return `pilot_${hex}`;
}

function buildSnippet(
  tab: SnippetTab,
  allowDrive: boolean,
  transport: SnippetTransport,
  endpoint: string,
  token: string,
): string {
  if (transport === "http") {
    if (tab === "claude") {
      return `claude mcp add --transport http pilot ${endpoint} --header "Authorization: Bearer ${token}"`;
    }
    return JSON.stringify({
      url: endpoint,
      headers: { Authorization: `Bearer ${token}` },
    });
  }

  const args = allowDrive ? ["mcp", "--allow-drive"] : ["mcp"];
  switch (tab) {
    case "claude":
      return `claude mcp add pilot -- pilot ${args.join(" ")}`;
    case "codex":
      return [
        "[mcp_servers.pilot]",
        'command = "pilot"',
        `args = [${args.map((arg) => `"${arg}"`).join(", ")}]`,
      ].join("\n");
    case "cursor":
      return JSON.stringify(
        {
          mcpServers: {
            pilot: {
              command: "pilot",
              args,
            },
          },
        },
        null,
        2,
      );
  }
}

export function McpPage({ config, update }: PageProps) {
  const { t } = useI18n();
  const mcp = config.mcp;
  const [tab, setTab] = useState<SnippetTab>("claude");
  const [transport, setTransport] = useState<SnippetTransport>("stdio");
  const tabBaseId = useId();
  const [tokenExists, setTokenExists] = useState<boolean | null>(null);
  const [token, setToken] = useState<string | null>(null);
  const [tokenBusy, setTokenBusy] = useState(false);
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [tokenCopied, setTokenCopied] = useState<"idle" | "copied" | "failed">("idle");
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [catalog, setCatalog] = useState<McpCatalogView | null>(null);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [catalogBusy, setCatalogBusy] = useState<string | null>(null);

  const loadCatalog = async () => {
    setCatalogError(null);
    try {
      setCatalog(await backend.listMcpCatalog());
    } catch (err) {
      setCatalogError(`${t("mcp.integrations.loadError")} ${errorMessage(err)}`);
    }
  };

  useEffect(() => {
    void loadCatalog();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleCatalogAction = async (id: string, install: boolean) => {
    setCatalogBusy(id);
    setCatalogError(null);
    try {
      const view = install
        ? await backend.installMcpIntegration(id)
        : await backend.removeMcpIntegration(id);
      setCatalog(view);
      const installedIds = view.entries.filter((entry) => entry.installed).map((entry) => entry.id);
      update((draft) => {
        draft.mcp.installed = installedIds;
      });
    } catch (err) {
      setCatalogError(errorMessage(err));
      await loadCatalog();
    } finally {
      setCatalogBusy(null);
    }
  };

  useEffect(() => {
    let cancelled = false;
    backend
      .secretExists(SECRET_KEYS.mcpToken)
      .then((exists) => {
        if (!cancelled) setTokenExists(exists);
      })
      .catch(() => {
        if (!cancelled) setTokenExists(false);
      });
    return () => {
      cancelled = true;
      if (copyTimer.current) clearTimeout(copyTimer.current);
    };
  }, []);

  const handleGenerate = async () => {
    setTokenBusy(true);
    setTokenError(null);
    setTokenCopied("idle");
    const next = generateToken();
    try {
      await backend.setSecret(SECRET_KEYS.mcpToken, next);
      setToken(next);
      setTokenExists(true);
    } catch (err) {
      setTokenError(`${t("mcp.token.generateError")} ${errorMessage(err)}`);
    } finally {
      setTokenBusy(false);
    }
  };

  const handleRemoveToken = async () => {
    setTokenBusy(true);
    setTokenError(null);
    try {
      await backend.deleteSecret(SECRET_KEYS.mcpToken);
      setTokenExists(false);
      setToken(null);
      setTokenCopied("idle");
    } catch (err) {
      setTokenError(`${t("mcp.token.removeError")} ${errorMessage(err)}`);
    } finally {
      setTokenBusy(false);
    }
  };

  const handleCopyToken = async () => {
    if (!token) return;
    const ok = await copyText(token);
    if (copyTimer.current) clearTimeout(copyTimer.current);
    if (!ok) {
      setTokenCopied("failed");
      setTokenError(t("mcp.token.copyError"));
      copyTimer.current = setTimeout(() => setTokenCopied("idle"), 1800);
      return;
    }
    setTokenError(null);
    setTokenCopied("copied");
    copyTimer.current = setTimeout(() => setTokenCopied("idle"), 1800);
  };

  const portInvalid = mcp.port < 1024 || mcp.port > 65535;
  const endpoint = `http://127.0.0.1:${mcp.port}/mcp`;
  const snippetToken = token ?? HTTP_TOKEN_PLACEHOLDER;
  const snippet = buildSnippet(tab, mcp.allow_drive, transport, endpoint, snippetToken);
  const hintKey =
    tab === "claude"
      ? transport === "http"
        ? "mcp.snippets.claudeHttpHint"
        : "mcp.snippets.claudeHint"
      : tab === "codex"
        ? transport === "http"
          ? "mcp.snippets.codexHttpHint"
          : "mcp.snippets.codexHint"
        : transport === "http"
          ? "mcp.snippets.cursorHttpHint"
          : "mcp.snippets.cursorHint";

  return (
    <div className="space-y-5">
      <Notice tone="info" icon={Info}>
        {t("mcp.requiredNote")}
      </Notice>

      <SettingsCard
        icon={Server}
        title={t("mcp.server.title")}
        description={t("mcp.server.description")}
      >
        <div className="divide-y divide-line">
          <ToggleRow
            title={t("mcp.enabled.title")}
            description={t("mcp.enabled.description")}
            checked={mcp.enabled}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.mcp.enabled = checked;
              })
            }
          />

          <div className="grid gap-x-5 gap-y-4 py-3.5 sm:grid-cols-2">
            <Field
              label={t("mcp.port.title")}
              hint={portInvalid ? undefined : t("mcp.port.description")}
              htmlFor="mcp-port"
            >
              <NumberInput
                id="mcp-port"
                value={mcp.port}
                min={1024}
                max={65535}
                step={1}
                invalid={portInvalid}
                disabled={!mcp.enabled}
                onCommit={(value) =>
                  update((draft) => {
                    draft.mcp.port = value;
                  })
                }
              />
              {portInvalid ? (
                <p role="alert" className="mt-1.5 text-xs font-medium text-danger">
                  {t("mcp.port.invalid")}
                </p>
              ) : null}
            </Field>
          </div>

          <div className="py-3.5">
            <p className="text-[13px] text-secondary">
              {t("mcp.endpoint.label")}:{" "}
              <code
                data-testid="mcp-endpoint"
                className="rounded-md border border-line-strong bg-input px-1.5 py-0.5 font-mono text-[12.5px] text-primary"
              >
                {endpoint}
              </code>
            </p>
            <p className="mt-1 text-xs leading-relaxed text-muted">{t("mcp.endpoint.note")}</p>
          </div>

          <div className="py-3.5">
            <ToggleRow
              title={t("mcp.allowDrive.title")}
              description={t("mcp.allowDrive.description")}
              checked={mcp.allow_drive}
              onCheckedChange={(checked) =>
                update((draft) => {
                  draft.mcp.allow_drive = checked;
                })
              }
              tone="warning"
            />
            {mcp.allow_drive ? (
              <Notice tone="warning" icon={ShieldAlert} className="mt-3">
                {t("mcp.allowDrive.warning")}
              </Notice>
            ) : null}
          </div>

          <div className="py-3.5">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-medium text-primary">{t("mcp.token.title")}</span>
                  {tokenExists === null ? null : tokenExists ? (
                    <Badge variant="success">
                      <Check className="size-3" aria-hidden="true" />
                      {t("mcp.token.configured")}
                    </Badge>
                  ) : (
                    <Badge variant="neutral">{t("mcp.token.notConfigured")}</Badge>
                  )}
                </div>
                <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
                  {t("mcp.token.description")}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant={tokenExists ? "secondary" : "primary"}
                  size="sm"
                  onClick={() => void handleGenerate()}
                  disabled={tokenBusy || tokenExists === null}
                >
                  <KeyRound aria-hidden="true" />
                  {tokenExists ? t("mcp.token.regenerate") : t("mcp.token.generate")}
                </Button>
                {tokenExists ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => void handleRemoveToken()}
                    disabled={tokenBusy}
                    className="text-danger hover:bg-danger-bg hover:text-danger"
                  >
                    <Trash2 aria-hidden="true" />
                    {t("mcp.token.remove")}
                  </Button>
                ) : null}
              </div>
            </div>

            {token ? (
              <div className="mt-3 rounded-xl border border-accent-border bg-accent-soft p-3.5">
                <p className="text-xs leading-relaxed text-secondary">{t("mcp.token.revealNote")}</p>
                <div className="mt-2.5 flex flex-col gap-2 sm:flex-row sm:items-center">
                  <Input
                    readOnly
                    aria-label={t("mcp.token.title")}
                    value={token}
                    onFocus={(event) => event.currentTarget.select()}
                    spellCheck={false}
                    autoComplete="off"
                    className="min-w-0 flex-1 font-mono text-[12.5px]"
                  />
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void handleCopyToken()}
                    aria-label={tokenCopied === "copied" ? t("mcp.token.copied") : t("mcp.token.copy")}
                  >
                    {tokenCopied === "copied" ? (
                      <Check aria-hidden="true" className="text-success" />
                    ) : (
                      <KeyRound aria-hidden="true" />
                    )}
                    {tokenCopied === "copied" ? t("mcp.token.copied") : t("mcp.token.copy")}
                  </Button>
                </div>
              </div>
            ) : null}

            {tokenError ? (
              <p role="alert" className="mt-2 break-words text-xs font-medium text-danger">
                {tokenError}
              </p>
            ) : null}
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Plug}
        title={t("mcp.snippets.title")}
        description={t("mcp.snippets.description")}
      >
        <div className="mb-3.5 flex flex-wrap items-center gap-3">
          <span className="text-[13px] text-secondary">
            {t("mcp.snippets.transportLabel")}
          </span>
          <div
            role="group"
            aria-label={t("mcp.snippets.transportLabel")}
            className="inline-flex flex-wrap items-center gap-1 rounded-xl border border-line bg-input p-1"
          >
            {SNIPPET_TRANSPORTS.map((option) => {
              const active = transport === option;
              const label =
                option === "stdio"
                  ? t("mcp.snippets.transportStdio")
                  : t("mcp.snippets.transportHttp");
              return (
                <button
                  key={option}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setTransport(option)}
                  className={cn(
                    "inline-flex h-8 items-center rounded-lg px-3 text-[13px] font-medium transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
                    active
                      ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                      : "text-muted hover:bg-hover hover:text-primary",
                  )}
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>

        <div
          role="tablist"
          aria-label={t("mcp.snippets.tabsLabel")}
          className="inline-flex flex-wrap items-center gap-1 rounded-xl border border-line bg-input p-1"
        >
          {SNIPPET_TABS.map((item) => {
            const active = tab === item;
            const label = t(
              item === "claude"
                ? "mcp.snippets.claude"
                : item === "codex"
                  ? "mcp.snippets.codex"
                  : "mcp.snippets.cursor",
            );
            return (
              <button
                key={item}
                type="button"
                role="tab"
                id={`${tabBaseId}-tab-${item}`}
                aria-selected={active}
                aria-controls={`${tabBaseId}-panel`}
                onClick={() => setTab(item)}
                className={cn(
                  "inline-flex h-8 items-center rounded-lg px-3 text-[13px] font-medium transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
                  active
                    ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "text-muted hover:bg-hover hover:text-primary",
                )}
              >
                {label}
              </button>
            );
          })}
        </div>

        <div
          role="tabpanel"
          id={`${tabBaseId}-panel`}
          aria-labelledby={`${tabBaseId}-tab-${tab}`}
          className="mt-3.5"
        >
          <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
            <p className="text-[13px] text-secondary">{t(hintKey)}</p>
            <CopyButton
              text={snippet}
              label={t("mcp.snippets.copy")}
              copiedLabel={t("mcp.snippets.copied")}
              variant="secondary"
              size="sm"
            />
          </div>
          <pre className="pilot-code pilot-scroll overflow-auto rounded-xl p-4 font-mono text-[12.5px] leading-relaxed text-secondary">
            <code data-testid="mcp-snippet">{snippet}</code>
          </pre>
          <p className="mt-2.5 text-xs leading-relaxed text-muted">
            {transport === "stdio" ? t("mcp.snippets.drive") : t("mcp.snippets.driveHttp")}
          </p>
          <p className="mt-1 text-xs leading-relaxed text-muted">
            {transport === "stdio" ? t("mcp.snippets.requiresBrain") : t("mcp.snippets.requiresTray")}
          </p>
          {transport === "http" && token === null ? (
            <p className="mt-1 text-xs leading-relaxed text-warning">
              {t("mcp.snippets.tokenPlaceholderNote")}
            </p>
          ) : null}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Puzzle}
        title={t("mcp.integrations.title")}
        description={t("mcp.integrations.description")}
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="max-w-[62ch] text-[13px] leading-relaxed text-muted">
            {t("mcp.integrations.hint")}
          </p>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void loadCatalog()}
            disabled={catalogBusy !== null}
          >
            <RefreshCw aria-hidden="true" />
            {t("mcp.integrations.refresh")}
          </Button>
        </div>
        {catalogError ? (
          <Notice tone="danger" icon={ShieldAlert} className="mt-3">
            {catalogError}
          </Notice>
        ) : null}
        {catalog?.opencode_error ? (
          <Notice tone="warning" icon={ShieldAlert} className="mt-3">
            {t("mcp.integrations.opencodeError")} {catalog.opencode_error}
          </Notice>
        ) : null}
        {catalog === null ? (
          <p className="mt-4 text-[13px] text-muted">{t("mcp.integrations.loading")}</p>
        ) : catalog.entries.length === 0 ? (
          <p className="mt-4 text-[13px] text-muted">{t("mcp.integrations.empty")}</p>
        ) : (
          <ul className="mt-4 grid gap-3 lg:grid-cols-2" data-testid="mcp-integration-catalog">
            {catalog.entries.map((entry) => {
              const statusKey = `mcp.integrations.status.${entry.status}`;
              const busy = catalogBusy === entry.id;
              return (
                <li
                  key={entry.id}
                  data-testid={`mcp-entry-${entry.id}`}
                  className="flex flex-col gap-2 rounded-xl border border-line bg-raised p-4"
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-sm font-semibold text-primary">{entry.name}</p>
                      <p className="mt-0.5 text-xs text-muted">
                        {entry.target} · {entry.category}
                      </p>
                    </div>
                    <Badge
                      variant={
                        entry.status === "connected"
                          ? "success"
                          : entry.status === "failed"
                            ? "danger"
                            : entry.installed
                              ? "accent"
                              : "neutral"
                      }
                    >
                      {entry.status === "connected"
                        ? t("mcp.integrations.status.connected")
                        : entry.status === "failed"
                          ? t("mcp.integrations.status.failed")
                          : entry.installed
                            ? t("mcp.integrations.installed")
                            : t("mcp.integrations.notInstalled")}
                    </Badge>
                  </div>
                  <p className="text-[13px] leading-relaxed text-muted">{entry.description}</p>
                  {entry.command.length > 0 ? (
                    <p className="text-xs text-muted">
                      <span className="font-medium text-secondary">{t("mcp.integrations.command")}:</span>{" "}
                      <code className="rounded border border-line-strong bg-input px-1.5 py-0.5 font-mono text-[11.5px] text-primary">
                        {entry.command.join(" ")}
                      </code>
                    </p>
                  ) : entry.url ? (
                    <p className="break-all text-xs text-muted">
                      <span className="font-medium text-secondary">{t("mcp.integrations.command")}:</span>{" "}
                      <code className="rounded border border-line-strong bg-input px-1.5 py-0.5 font-mono text-[11.5px] text-primary">
                        {entry.url}
                      </code>
                    </p>
                  ) : null}
                  <p className="text-xs leading-relaxed text-muted">
                    <span className="font-medium text-secondary">{t("mcp.integrations.requires")}:</span>{" "}
                    {entry.requires}
                  </p>
                  <p className="text-xs leading-relaxed text-warning">
                    <span className="font-medium">{t("mcp.integrations.warning")}:</span> {entry.warning}
                  </p>
                  {entry.error ? (
                    <p role="alert" className="break-words text-xs font-medium text-danger">
                      {entry.error}
                    </p>
                  ) : null}
                  <div className="mt-auto flex flex-wrap items-center gap-2 pt-1">
                    <Button
                      variant={entry.installed ? "ghost" : "primary"}
                      size="sm"
                      disabled={busy || catalogBusy !== null}
                      onClick={() => void handleCatalogAction(entry.id, !entry.installed)}
                    >
                      {entry.installed ? (
                        <Trash2 aria-hidden="true" />
                      ) : (
                        <Download aria-hidden="true" />
                      )}
                      {busy
                        ? t("mcp.integrations.busy")
                        : entry.installed
                          ? t("mcp.integrations.remove")
                          : t("mcp.integrations.install")}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => void backend.openUrl(entry.docs_url)}
                    >
                      <ExternalLink aria-hidden="true" />
                      {t("mcp.integrations.docs")}
                    </Button>
                    {!entry.installed && entry.status !== "not_installed" ? (
                      <span className="text-xs text-muted">{t(statusKey as never)}</span>
                    ) : null}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </SettingsCard>

      <SettingsCard
        icon={Wrench}
        title={t("mcp.tools.title")}
        description={t("mcp.tools.description")}
      >
        <ul className="divide-y divide-line">
          {MCP_TOOLS.map((tool) => (
            <li key={tool} className="flex items-start gap-3 py-3 first:pt-0 last:pb-0">
              <span
                aria-hidden="true"
                className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-lg border border-line-strong bg-raised text-secondary"
              >
                <Terminal className="size-4" />
              </span>
              <div className="min-w-0">
                <code className="font-mono text-[13px] font-semibold text-primary">{tool}</code>
                <p className="mt-0.5 text-[13px] leading-relaxed text-muted">
                  {t(`mcp.tools.names.${tool}`)}
                </p>
              </div>
            </li>
          ))}
        </ul>
        <div className="mt-4">
          <Notice tone="info" icon={Info}>
            {t("mcp.tools.note")}
          </Notice>
        </div>
      </SettingsCard>
    </div>
  );
}
