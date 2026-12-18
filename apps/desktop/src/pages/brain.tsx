import { useCallback, useState } from "react";
import {
  Activity,
  BrainCircuit,
  CheckCircle2,
  Info,
  SlidersHorizontal,
  TriangleAlert,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import {
  DEFAULT_MODEL_BY_KIND,
  effectiveBrainModel,
  formatBrainProvider,
  parseBrainProvider,
  providerKindNeedsModel,
} from "../lib/brain-provider";
import { useI18n } from "../i18n";
import { BRAIN_PROVIDERS, type BrainProviderKind } from "../lib/types";
import { NumberInput } from "../components/number-input";
import { SecretField } from "../components/secret-field";
import {
  Button,
  Field,
  Input,
  Notice,
  Select,
  SettingsCard,
  ToggleRow,
  type SelectOption,
} from "../components/ui";
import type { PageProps } from "./general";

interface TestResult {
  ok: boolean;
  message: string;
}

export function BrainPage({ config, update }: PageProps) {
  const { t } = useI18n();
  const brain = config.brain;
  const parsed = parseBrainProvider(brain.provider);
  const kind = parsed.kind;
  const needsModel = providerKindNeedsModel(kind);
  const [modelDraft, setModelDraft] = useState(() => effectiveBrainModel(kind, parsed.model));
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<TestResult | null>(null);

  const handleKindChange = (nextKind: BrainProviderKind) => {
    const nextModel = DEFAULT_MODEL_BY_KIND[nextKind] ?? "";
    setModelDraft(nextModel);
    setTestResult(null);
    update((draft) => {
      draft.brain.provider = formatBrainProvider(nextKind, nextModel);
    });
  };

  const handleModelChange = (value: string) => {
    setModelDraft(value);
    setTestResult(null);
    update((draft) => {
      draft.brain.provider = formatBrainProvider(kind, value);
    });
  };

  const runTest = useCallback(async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const message = await backend.testBrain(brain.provider);
      setTestResult({ ok: true, message });
    } catch (err) {
      setTestResult({ ok: false, message: errorMessage(err) });
    } finally {
      setTesting(false);
    }
  }, [brain.provider]);

  const languageOptions: SelectOption[] = [
    { value: "cs", label: t("brain.language.cs") },
    { value: "en", label: t("brain.language.en") },
  ];
  if (!languageOptions.some((option) => option.value === brain.language)) {
    languageOptions.push({ value: brain.language, label: brain.language });
  }

  const examples: Record<BrainProviderKind, string> = {
    auto: t("brain.examples.auto"),
    "fake:demo": t("brain.examples.fake"),
    opencode: t("brain.examples.opencode"),
    "openai-compatible": t("brain.examples.openaiCompatible"),
    ollama: t("brain.examples.ollama"),
    openrouter: t("brain.examples.openrouter"),
    deepseek: t("brain.examples.deepseek"),
    openai: t("brain.examples.openai"),
  };

  return (
    <div className="space-y-5">
      <Notice tone="info" icon={Info} title={t("brain.privacy.title")}>
        {t("brain.privacy.body")}
      </Notice>
      <SettingsCard
        icon={BrainCircuit}
        title={t("brain.provider.title")}
        description={t("brain.provider.description")}
      >
        <div className="grid gap-x-5 gap-y-4 sm:grid-cols-2">
          <Field label={t("brain.provider.label")} htmlFor="brain-provider">
            <Select
              id="brain-provider"
              value={kind}
              options={BRAIN_PROVIDERS.map((provider) => ({
                value: provider,
                label: t(`brain.providers.${provider}.name`),
              }))}
              onChange={(event) => handleKindChange(event.target.value as BrainProviderKind)}
            />
          </Field>
          {needsModel ? (
            <Field label={t("brain.model.label")} hint={t("brain.model.hint")} htmlFor="brain-model">
              <Input
                id="brain-model"
                value={modelDraft}
                placeholder={t(`brain.modelPlaceholder.${kind}`)}
                spellCheck={false}
                autoComplete="off"
                className="font-mono text-[13px]"
                onChange={(event) => handleModelChange(event.target.value)}
              />
            </Field>
          ) : null}
        </div>

        <p className="mt-3 text-[13px] leading-relaxed text-muted">
          {t(`brain.providers.${kind}.description`)}
        </p>

        <div className="mt-4 flex flex-col gap-2 rounded-xl border border-line bg-raised px-4 py-3">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="text-muted">{t("brain.examples.label")}:</span>
            <code className="rounded-md border border-line-strong bg-input px-2 py-0.5 font-mono text-[12px] text-secondary">
              {examples[kind]}
            </code>
          </div>
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="text-muted">{t("brain.spec.label")}:</span>
            <code
              data-testid="brain-provider-spec"
              className="rounded-md border border-accent-border bg-accent-soft px-2 py-0.5 font-mono text-[12px] text-accent"
            >
              {brain.provider}
            </code>
          </div>
        </div>

        {(kind === "opencode" || kind === "auto") && (
          <div className="mt-5 rounded-xl border border-line bg-raised p-4">
            <p className="text-[13px] font-semibold text-primary">{t("brain.opencode.section")}</p>
            {kind === "auto" ? (
              <p className="mt-1 flex items-start gap-2 text-xs leading-relaxed text-muted">
                <Info className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                {t("brain.opencode.autoNote")}
              </p>
            ) : null}
            <div className="mt-3 grid gap-x-5 gap-y-4 sm:grid-cols-2">
              <Field
                label={t("brain.opencode.urlLabel")}
                hint={t("brain.opencode.urlHint")}
                htmlFor="brain-opencode-url"
              >
                <Input
                  id="brain-opencode-url"
                  type="url"
                  value={brain.opencode_url}
                  placeholder={t("brain.opencode.urlPlaceholder")}
                  spellCheck={false}
                  autoComplete="off"
                  className="font-mono text-[13px]"
                  onChange={(event) =>
                    update((draft) => {
                      draft.brain.opencode_url = event.target.value;
                    })
                  }
                />
              </Field>
              <Field
                label={t("brain.opencode.passwordFileLabel")}
                hint={t("brain.opencode.passwordFileHint")}
                htmlFor="brain-opencode-file"
              >
                <Input
                  id="brain-opencode-file"
                  value={brain.opencode_password_file}
                  placeholder={t("brain.opencode.passwordFilePlaceholder")}
                  spellCheck={false}
                  autoComplete="off"
                  className="font-mono text-[12.5px]"
                  onChange={(event) =>
                    update((draft) => {
                      draft.brain.opencode_password_file = event.target.value;
                    })
                  }
                />
              </Field>
            </div>
          </div>
        )}

        {kind === "auto" ? (
          <div className="mt-4">
            <Notice tone="info" icon={Info}>
              {t("brain.autoNote")}
            </Notice>
          </div>
        ) : null}

        {kind === "openai" ? (
          <div className="mt-5">
            <SecretField secretKey="brain_openai_api_key" label={t("secrets.keys.brainOpenAi")} />
          </div>
        ) : null}

        {kind === "openrouter" ? (
          <div className="mt-5">
            <SecretField
              secretKey="brain_openrouter_api_key"
              label={t("secrets.keys.brainOpenRouter")}
            />
          </div>
        ) : null}

        {kind === "deepseek" ? (
          <div className="mt-5">
            <SecretField
              secretKey="brain_deepseek_api_key"
              label={t("secrets.keys.brainDeepSeek")}
            />
          </div>
        ) : null}

        {kind === "openai-compatible" ? (
          <div className="mt-5 space-y-4">
            <Field
              label={t("brain.openaiCompatible.baseUrlLabel")}
              hint={t("brain.openaiCompatible.baseUrlHint")}
              htmlFor="brain-openai-compatible-url"
            >
              <Input
                id="brain-openai-compatible-url"
                type="url"
                value={brain.openai_compatible_base_url}
                placeholder={t("brain.openaiCompatible.baseUrlPlaceholder")}
                spellCheck={false}
                autoComplete="off"
                className="font-mono text-[13px]"
                onChange={(event) =>
                  update((draft) => {
                    draft.brain.openai_compatible_base_url = event.target.value;
                  })
                }
              />
            </Field>
            <SecretField
              secretKey="brain_openai_compatible_api_key"
              label={t("secrets.keys.brainOpenAiCompatible")}
            />
            <p className="text-xs leading-relaxed text-muted">{t("brain.compatNote")}</p>
          </div>
        ) : null}

        {kind === "ollama" ? (
          <div className="mt-5 space-y-4">
            <Field
              label={t("brain.ollama.baseUrlLabel")}
              hint={t("brain.ollama.baseUrlHint")}
              htmlFor="brain-ollama-url"
            >
              <Input
                id="brain-ollama-url"
                type="url"
                value={brain.ollama_url}
                placeholder={t("brain.ollama.baseUrlPlaceholder")}
                spellCheck={false}
                autoComplete="off"
                className="font-mono text-[13px]"
                onChange={(event) =>
                  update((draft) => {
                    draft.brain.ollama_url = event.target.value;
                  })
                }
              />
            </Field>
            <Notice tone="info" icon={Info}>
              {t("brain.ollamaNote")}
            </Notice>
          </div>
        ) : null}

        {kind === "fake:demo" ? (
          <div className="mt-5">
            <Notice tone="neutral" icon={Info}>
              {t("brain.fakeNote")}
            </Notice>
          </div>
        ) : null}

        <div className="mt-5 space-y-3 border-t border-line pt-4">
          <div className="flex flex-wrap items-center gap-3">
            <Button variant="secondary" size="sm" onClick={() => void runTest()} disabled={testing}>
              <Activity aria-hidden="true" className={testing ? "pilot-anim-dot" : undefined} />
              {testing ? t("brain.test.testing") : t("brain.test.button")}
            </Button>
            <p className="text-xs leading-relaxed text-muted">{t("brain.test.hint")}</p>
          </div>
          <div aria-live="polite">
            {testResult ? (
              <Notice
                tone={testResult.ok ? "success" : "danger"}
                icon={testResult.ok ? CheckCircle2 : TriangleAlert}
                title={testResult.ok ? t("brain.test.successTitle") : t("brain.test.errorTitle")}
              >
                <p className="break-words font-mono text-xs">{testResult.message}</p>
              </Notice>
            ) : null}
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={SlidersHorizontal}
        title={t("brain.behaviour.title")}
        description={t("brain.behaviour.description")}
      >
        <div className="grid gap-x-5 gap-y-4 sm:grid-cols-2">
          <Field label={t("brain.language.label")} hint={t("brain.language.hint")} htmlFor="brain-language">
            <Select
              id="brain-language"
              value={brain.language}
              options={languageOptions}
              onChange={(event) =>
                update((draft) => {
                  draft.brain.language = event.target.value;
                })
              }
            />
          </Field>
          <Field
            label={t("brain.confirmTimeout.label")}
            hint={t("brain.confirmTimeout.description")}
            htmlFor="brain-confirm-timeout"
          >
            <div className="flex items-center gap-2">
              <NumberInput
                id="brain-confirm-timeout"
                value={brain.confirm_timeout_secs}
                min={5}
                max={300}
                step={5}
                onCommit={(value) =>
                  update((draft) => {
                    draft.brain.confirm_timeout_secs = value;
                  })
                }
              />
              <span className="text-[13px] text-muted">s</span>
            </div>
          </Field>
          <Field
            label={t("brain.fastModel.label")}
            hint={t("brain.fastModel.description")}
            htmlFor="brain-fast-model"
            className="sm:col-span-2"
          >
            <Input
              id="brain-fast-model"
              value={brain.fast_model}
              placeholder={t("brain.fastModel.placeholder")}
              spellCheck={false}
              autoComplete="off"
              className="max-w-md font-mono text-[13px]"
              onChange={(event) =>
                update((draft) => {
                  draft.brain.fast_model = event.target.value;
                })
              }
            />
          </Field>
        </div>

        <div className="mt-4 space-y-1 border-t border-line pt-1">
          <ToggleRow
            title={t("brain.adaptive.title")}
            description={t("brain.adaptive.description")}
            checked={brain.adaptive_effort}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.brain.adaptive_effort = checked;
              })
            }
          />
          <ToggleRow
            title={t("brain.vision.title")}
            description={t("brain.vision.description")}
            checked={brain.vision}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.brain.vision = checked;
              })
            }
          />
        </div>
      </SettingsCard>
    </div>
  );
}
