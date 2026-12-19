import { useCallback, useEffect, useId, useState } from "react";
import { BookOpen, Plus, RefreshCw, Search, Trash2, TriangleAlert } from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { useI18n } from "../i18n";
import { cn } from "../lib/cn";
import type { KnowledgeCategory, KnowledgeEntry } from "../lib/types";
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

export function MemoryPage(_props: PageProps) {
  const { t } = useI18n();
  const baseId = useId();
  const categoryId = `${baseId}-category`;
  const titleId = `${baseId}-title`;
  const textId = `${baseId}-text`;
  const tagsId = `${baseId}-tags`;
  const searchId = `${baseId}-search`;
  const filterId = `${baseId}-filter`;

  const [entries, setEntries] = useState<KnowledgeEntry[]>([]);
  const [categories, setCategories] = useState<KnowledgeCategory[]>([]);
  const [query, setQuery] = useState("");
  const [appliedQuery, setAppliedQuery] = useState("");
  const [categoryFilter, setCategoryFilter] = useState("");
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [category, setCategory] = useState("");
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const [tags, setTags] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const load = useCallback(
    async (nextQuery: string, nextCategory: string) => {
      setLoading(true);
      setLoadError(null);
      try {
        const [nextEntries, nextCategories] = await Promise.all([
          backend.searchKnowledge(nextQuery, nextCategory || null, 200),
          backend.getKnowledgeCategories(),
        ]);
        setEntries(Array.isArray(nextEntries) ? nextEntries : []);
        setCategories(Array.isArray(nextCategories) ? nextCategories : []);
      } catch (err) {
        setLoadError(errorMessage(err));
      } finally {
        setLoading(false);
      }
    },
    [],
  );

  useEffect(() => {
    void load(appliedQuery, categoryFilter);
  }, [load, appliedQuery, categoryFilter]);

  const applySearch = () => {
    setAppliedQuery(query.trim());
  };

  const clearSearch = () => {
    setQuery("");
    setAppliedQuery("");
    setCategoryFilter("");
  };

  const addEntry = async () => {
    const cleanText = text.trim();
    if (!cleanText) {
      setActionError(t("memory.form.invalid"));
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      const tagList = tags
        .split(",")
        .map((tag) => tag.trim())
        .filter(Boolean);
      await backend.addKnowledgeEntry(category, title, cleanText, tagList);
      setCategory("");
      setTitle("");
      setText("");
      setTags("");
      await load(appliedQuery, categoryFilter);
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
      await backend.deleteKnowledgeEntry(id);
      await load(appliedQuery, categoryFilter);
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
      await backend.clearKnowledge();
      await load(appliedQuery, categoryFilter);
    } catch (err) {
      setActionError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const totalCount = categories.reduce((sum, item) => sum + item.count, 0);
  const categoryOptions: SelectOption[] = [
    { value: "", label: t("memory.entries.allCategories") },
    ...categories.map((item) => ({
      value: item.name,
      label: `${item.name} (${item.count})`,
    })),
  ];
  const sorted = [...entries].sort((a, b) => b.id - a.id);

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
        icon={Search}
        title={t("memory.entries.title")}
        description={t("memory.entries.description")}
        action={
          <div className="flex items-center gap-2">
            <Badge variant="neutral">
              {t("memory.entries.count", { count: totalCount })}
            </Badge>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => void load(appliedQuery, categoryFilter)}
              disabled={loading || busy}
            >
              <RefreshCw aria-hidden="true" className={cn(loading && "pilot-anim-spin")} />
              {t("memory.entries.refresh")}
            </Button>
            <Button
              variant="danger-soft"
              size="sm"
              onClick={() => void clearAll()}
              disabled={busy || totalCount === 0}
            >
              <Trash2 aria-hidden="true" />
              {t("memory.entries.clearAll")}
            </Button>
          </div>
        }
      >
        <form
          className="grid gap-3 sm:grid-cols-[minmax(0,2fr)_minmax(0,1fr)_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault();
            applySearch();
          }}
        >
          <Field label={t("memory.entries.searchLabel")} htmlFor={searchId}>
            <Input
              id={searchId}
              type="search"
              value={query}
              placeholder={t("memory.entries.searchPlaceholder")}
              onChange={(event) => setQuery(event.target.value)}
              autoComplete="off"
            />
          </Field>
          <Field label={t("memory.entries.categoryFilterLabel")} htmlFor={filterId}>
            <Select
              id={filterId}
              value={categoryFilter}
              options={categoryOptions}
              onChange={(event) => setCategoryFilter(event.target.value)}
            />
          </Field>
          <div className="flex gap-2">
            <Button type="submit" variant="secondary" size="md" disabled={loading || busy}>
              <Search aria-hidden="true" />
              {t("memory.entries.searchButton")}
            </Button>
            {appliedQuery || categoryFilter ? (
              <Button type="button" variant="ghost" size="md" onClick={clearSearch}>
                {t("memory.entries.clearSearch")}
              </Button>
            ) : null}
          </div>
        </form>

        <div className="mt-4">
          {loadError ? (
            <Notice tone="danger" icon={TriangleAlert} title={t("memory.entries.loadError")}>
              <p className="font-mono text-xs">{loadError}</p>
            </Notice>
          ) : loading && sorted.length === 0 ? (
            <p className="text-[13px] text-muted">{t("memory.entries.loading")}</p>
          ) : sorted.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed border-line-strong bg-raised/60 px-4 py-7 text-center">
              <BookOpen aria-hidden="true" className="size-5 text-faint" />
              <p className="text-[13px] text-muted">
                {appliedQuery || categoryFilter
                  ? t("memory.entries.noResults")
                  : t("memory.entries.empty")}
              </p>
            </div>
          ) : (
            <>
              {appliedQuery || categoryFilter ? (
                <p className="mb-2 text-xs text-muted">
                  {t("memory.entries.resultCount", { count: sorted.length })}
                </p>
              ) : null}
              <ul className="divide-y divide-line rounded-xl border border-line bg-raised/50">
                {sorted.map((entry) => (
                  <li key={entry.id} className="flex items-start justify-between gap-3 px-4 py-3">
                    <div className="min-w-0">
                      <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-primary">
                        <span className="font-mono text-xs text-faint">#{entry.id}</span>
                        <Badge variant="outline">{entry.category || "general"}</Badge>
                        <span>{entry.title || t("memory.entries.untitled")}</span>
                      </p>
                      <p className="mt-1.5 break-words text-[13px] leading-relaxed text-secondary">
                        {entry.text}
                      </p>
                      {entry.tags.length > 0 ? (
                        <p className="mt-2 flex flex-wrap gap-1.5">
                          {entry.tags.map((tag) => (
                            <Badge key={tag} variant="neutral" className="text-[11px]">
                              #{tag}
                            </Badge>
                          ))}
                        </p>
                      ) : null}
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
            </>
          )}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Plus}
        title={t("memory.form.title")}
        description={t("memory.form.description")}
      >
        <form
          className="grid gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            void addEntry();
          }}
        >
          <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
            <Field
              label={t("memory.form.categoryLabel")}
              hint={t("memory.form.categoryHint")}
              htmlFor={categoryId}
            >
              <Input
                id={categoryId}
                value={category}
                placeholder={t("memory.form.categoryPlaceholder")}
                onChange={(event) => {
                  setCategory(event.target.value);
                  if (actionError) setActionError(null);
                }}
                autoComplete="off"
                spellCheck={false}
                maxLength={60}
              />
            </Field>
            <Field label={t("memory.form.titleLabel")} htmlFor={titleId}>
              <Input
                id={titleId}
                value={title}
                placeholder={t("memory.form.titlePlaceholder")}
                onChange={(event) => {
                  setTitle(event.target.value);
                  if (actionError) setActionError(null);
                }}
                autoComplete="off"
                maxLength={120}
              />
            </Field>
          </div>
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
              maxLength={1200}
            />
          </Field>
          <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-end">
            <Field label={t("memory.form.tagsLabel")} htmlFor={tagsId}>
              <Input
                id={tagsId}
                value={tags}
                placeholder={t("memory.form.tagsPlaceholder")}
                onChange={(event) => setTags(event.target.value)}
                autoComplete="off"
              />
            </Field>
            <Button type="submit" variant="secondary" size="md" disabled={busy}>
              <Plus aria-hidden="true" />
              {t("memory.form.add")}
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
