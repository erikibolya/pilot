import { useCallback, useEffect, useId, useState } from "react";
import { BookOpen, Plus, RefreshCw, Trash2, TriangleAlert } from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { cn } from "../lib/cn";
import type { KnowledgeEntry } from "../lib/types";
import {
  Badge,
  Button,
  Field,
  Input,
  Notice,
  SettingsCard,
} from "../components/ui";
import type { PageProps } from "./general";

export function MemoryPage(_props: PageProps) {
  const { t } = useI18n();
  const baseId = useId();
  const topicId = `${baseId}-topic`;
  const textId = `${baseId}-text`;

  const [entries, setEntries] = useState<KnowledgeEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [topic, setTopic] = useState("");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const next = await backend.getKnowledge();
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

  const addEntry = async () => {
    const cleanTopic = topic.trim();
    const cleanText = text.trim();
    if (!cleanText) {
      setActionError(t("memory.form.invalid"));
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.addKnowledgeEntry(cleanTopic, cleanText);
      setEntries(next);
      setTopic("");
      setText("");
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const removeEntry = async (id: number) => {
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.deleteKnowledgeEntry(id);
      setEntries(next);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const clearAll = async () => {
    setBusy(true);
    setActionError(null);
    try {
      const next = await backend.clearKnowledge();
      setEntries(next);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const sorted = [...entries].sort((a, b) => a.id - b.id);

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={BookOpen}
        title={t("memory.about.title")}
        description={t("memory.about.description")}
      >
        <Notice tone="info" icon={TriangleAlert}>
          {t("memory.about.notice")}
        </Notice>
      </SettingsCard>

      <SettingsCard
        icon={BookOpen}
        title={t("memory.entries.title")}
        description={t("memory.entries.description")}
        action={
          <div className="flex items-center gap-2">
            <Badge variant="neutral">
              {t("memory.entries.count", { count: sorted.length })}
            </Badge>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => void load()}
              disabled={loading || busy}
            >
              <RefreshCw aria-hidden="true" className={cn(loading && "pilot-anim-spin")} />
              {t("memory.entries.refresh")}
            </Button>
            <Button
              variant="danger-soft"
              size="sm"
              onClick={() => void clearAll()}
              disabled={busy || sorted.length === 0}
            >
              <Trash2 aria-hidden="true" />
              {t("memory.entries.clearAll")}
            </Button>
          </div>
        }
      >
        {loadError ? (
          <Notice tone="danger" icon={TriangleAlert} title={t("memory.entries.loadError")}>
            <p className="font-mono text-xs">{loadError}</p>
          </Notice>
        ) : loading && sorted.length === 0 ? (
          <p className="text-[13px] text-muted">{t("memory.entries.loading")}</p>
        ) : sorted.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-line-strong bg-raised/60 px-4 py-7 text-center">
            <BookOpen aria-hidden="true" className="size-5 text-faint" />
            <p className="text-[13px] text-muted">{t("memory.entries.empty")}</p>
          </div>
        ) : (
          <ul className="divide-y divide-line rounded-xl border border-line bg-raised/50">
            {sorted.map((entry) => (
              <li key={entry.id} className="flex items-start justify-between gap-3 px-4 py-3">
                <div className="min-w-0">
                  <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-primary">
                    <span className="font-mono text-xs text-faint">#{entry.id}</span>
                    {entry.topic ? (
                      <Badge variant="outline">{entry.topic}</Badge>
                    ) : (
                      <span className="text-xs text-muted">{t("memory.entries.noTopic")}</span>
                    )}
                  </p>
                  <p className="mt-1.5 break-words text-[13px] leading-relaxed text-secondary">
                    {entry.text}
                  </p>
                </div>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("memory.entries.remove", { id: entry.id })}
                  title={t("memory.entries.remove", { id: entry.id })}
                  onClick={() => void removeEntry(entry.id)}
                  disabled={busy}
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
        icon={Plus}
        title={t("memory.form.title")}
        description={t("memory.form.description")}
      >
        <form
          className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault();
            void addEntry();
          }}
        >
          <Field label={t("memory.form.topicLabel")} htmlFor={topicId}>
            <Input
              id={topicId}
              value={topic}
              placeholder={t("memory.form.topicPlaceholder")}
              onChange={(event) => {
                setTopic(event.target.value);
                if (actionError) setActionError(null);
              }}
              autoComplete="off"
              spellCheck={false}
              maxLength={60}
            />
          </Field>
          <Field label={t("memory.form.textLabel")} htmlFor={textId}>
            <Input
              id={textId}
              value={text}
              placeholder={t("memory.form.textPlaceholder")}
              onChange={(event) => {
                setText(event.target.value);
                if (actionError) setActionError(null);
              }}
              autoComplete="off"
              maxLength={400}
            />
          </Field>
          <Button type="submit" variant="secondary" size="md" disabled={busy}>
            <Plus aria-hidden="true" />
            {t("memory.form.add")}
          </Button>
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
