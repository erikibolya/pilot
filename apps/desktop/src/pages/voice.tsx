import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  Activity,
  AudioLines,
  Box,
  Cloud,
  Cpu,
  GitMerge,
  Loader2,
  Mic,
  Radio,
  SlidersHorizontal,
  Square,
  Volume2,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { createIdleSttTest } from "../lib/defaults";
import { useI18n } from "../i18n";
import {
  STT_ENGINES,
  type PilotConfig,
  type SttEngineKind,
  type SttTestSnapshot,
} from "../lib/types";
import { cn } from "../lib/cn";
import { HotkeyInput } from "../components/hotkey-input";
import { SecretField } from "../components/secret-field";
import { SttTestPanel } from "../components/stt-test-panel";
import {
  Badge,
  Button,
  Field,
  Input,
  Notice,
  Select,
  SelectedMark,
  SettingsCard,
  Slider,
  ToggleRow,
  type SelectOption,
} from "../components/ui";
import type { PageProps } from "./general";

const ENGINE_ICONS: Record<SttEngineKind, LucideIcon> = {
  "local-gpu": Zap,
  "local-cpu": Cpu,
  "native-onnx": Box,
  "cloud-http": Cloud,
  "cloud-stream": Radio,
  hybrid: GitMerge,
};

const LOCAL_ENGINES: SttEngineKind[] = ["local-gpu", "local-cpu"];

const HYBRID_FINAL_OPTIONS: { value: SttEngineKind; labelKey: "voice.hybrid.finalEngine.cloudHttp" | "voice.hybrid.finalEngine.localGpu" | "voice.hybrid.finalEngine.localCpu" }[] = [
  { value: "cloud-http", labelKey: "voice.hybrid.finalEngine.cloudHttp" },
  { value: "local-gpu", labelKey: "voice.hybrid.finalEngine.localGpu" },
  { value: "local-cpu", labelKey: "voice.hybrid.finalEngine.localCpu" },
];

function vadMood(value: number): "low" | "medium" | "high" {
  if (value <= 0.01) return "low";
  if (value <= 0.035) return "medium";
  return "high";
}

export interface VoicePageProps extends PageProps {
  flushSave?: () => Promise<void>;
}

export function VoicePage({ config, update, flushSave }: VoicePageProps) {
  const { t } = useI18n();
  const [microphones, setMicrophones] = useState<string[] | null>(null);
  const [sttTest, setSttTest] = useState<SttTestSnapshot>(() => createIdleSttTest());
  const [testActionPending, setTestActionPending] = useState(false);
  const sttTestRef = useRef(sttTest);
  const lastEngineRef = useRef(config.voice.engine);
  const hotkeyDescId = useId();

  useEffect(() => {
    let cancelled = false;
    backend
      .listMicrophones()
      .then((list) => {
        if (!cancelled) setMicrophones(list);
      })
      .catch(() => {
        if (!cancelled) setMicrophones([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    sttTestRef.current = sttTest;
  }, [sttTest]);

  // Subscribe to live test updates (preparing/listening/transcribing/done/error).
  // Leaving the Voice page stops an active test so the microphone never stays
  // open in the background.
  useEffect(() => {
    let cancelled = false;
    backend
      .getSttTest()
      .then((snapshot) => {
        if (!cancelled && snapshot.active) {
          sttTestRef.current = snapshot;
          setSttTest(snapshot);
        }
      })
      .catch(() => undefined);
    const unlisten = backend.onSttTest((snapshot) => {
      if (cancelled) return;
      sttTestRef.current = snapshot;
      setSttTest(snapshot);
    });
    return () => {
      cancelled = true;
      void unlisten.then((fn) => fn()).catch(() => undefined);
      if (sttTestRef.current.active) {
        void backend.stopSttTest().catch(() => undefined);
      }
    };
  }, []);

  const voice = config.voice;
  const engine = voice.engine;
  const isLocal = LOCAL_ENGINES.includes(engine);
  const isNative = engine === "native-onnx";
  const isCloudHttp = engine === "cloud-http";
  const isCloudStream = engine === "cloud-stream";
  const isHybrid = engine === "hybrid";

  // Switching the engine invalidates a finished result from the previous engine.
  useEffect(() => {
    if (lastEngineRef.current === engine) return;
    lastEngineRef.current = engine;
    if (!sttTestRef.current.active) {
      const idle = createIdleSttTest();
      sttTestRef.current = idle;
      setSttTest(idle);
    }
  }, [engine]);

  const runTest = useCallback(async () => {
    const current = sttTestRef.current;
    if (current.active) {
      if (current.state === "transcribing") return;
      setTestActionPending(true);
      try {
        const snapshot = await backend.stopSttTest();
        if (!snapshot.active) {
          sttTestRef.current = snapshot;
          setSttTest(snapshot);
        }
      } catch (err) {
        const failed: SttTestSnapshot = {
          ...current,
          active: false,
          state: "error",
          detail: errorMessage(err),
          reason: "",
        };
        sttTestRef.current = failed;
        setSttTest(failed);
      } finally {
        setTestActionPending(false);
      }
      return;
    }

    const preparing: SttTestSnapshot = {
      ...createIdleSttTest(),
      active: true,
      state: "preparing",
      engine,
    };
    sttTestRef.current = preparing;
    setSttTest(preparing);
    setTestActionPending(true);
    try {
      // Make sure engine/model changes are persisted before the runtime reads
      // the config for the test.
      await flushSave?.();
      const snapshot = await backend.startSttTest();
      sttTestRef.current = snapshot;
      setSttTest(snapshot);
    } catch (err) {
      const failed: SttTestSnapshot = {
        ...createIdleSttTest(),
        state: "error",
        detail: errorMessage(err),
      };
      sttTestRef.current = failed;
      setSttTest(failed);
    } finally {
      setTestActionPending(false);
    }
  }, [engine, flushSave]);

  const testActive = sttTest.active;
  const testTranscribing = sttTest.state === "transcribing";

  // pilot-settings validates the dictation language as "cs" or "en" (fallback "cs").
  const languageOptions: SelectOption[] = [
    { value: "cs", label: t("voice.language.cs") },
    { value: "en", label: t("voice.language.en") },
  ];
  if (!languageOptions.some((option) => option.value === voice.language)) {
    languageOptions.push({ value: voice.language, label: voice.language });
  }

  const hybridFinalOptions: SelectOption[] = HYBRID_FINAL_OPTIONS.map((option) => ({
    value: option.value,
    label: t(option.labelKey),
  }));
  if (
    !hybridFinalOptions.some((option) => option.value === voice.hybrid_final_engine) &&
    voice.hybrid_final_engine
  ) {
    hybridFinalOptions.push({
      value: voice.hybrid_final_engine,
      label: voice.hybrid_final_engine,
    });
  }

  const languageField = (
    <Field
      label={t("voice.language.label")}
      hint={t("voice.language.hint")}
      htmlFor="voice-language"
    >
      <Select
        id="voice-language"
        value={voice.language}
        options={languageOptions}
        onChange={(event) =>
          update((draft) => {
            draft.voice.language = event.target.value;
          })
        }
      />
    </Field>
  );

  const streamFields = (
    <>
      <Field label={t("voice.cloudStream.provider.label")} htmlFor="voice-stream-provider">
        <Select
          id="voice-stream-provider"
          value={voice.cloud_stream_provider}
          options={[{ value: "deepgram", label: t("voice.cloudStream.provider.deepgram") }]}
          onChange={(event) =>
            update((draft) => {
              draft.voice.cloud_stream_provider = event.target.value;
            })
          }
        />
      </Field>
      <Field label={t("voice.cloudStream.model.label")} htmlFor="voice-stream-model">
        <Input
          id="voice-stream-model"
          value={voice.cloud_stream_model}
          placeholder={t("voice.cloudStream.model.placeholder")}
          onChange={(event) =>
            update((draft) => {
              draft.voice.cloud_stream_model = event.target.value;
            })
          }
        />
      </Field>
      <div className="sm:col-span-2">
        <SecretField
          secretKey="stt_cloud_stream_api_key"
          label={t("secrets.keys.sttCloudStream")}
        />
        <p className="mt-2 text-xs leading-relaxed text-muted">{t("voice.cloudStream.hint")}</p>
      </div>
    </>
  );

  /* Microphone options */
  const micValue = voice.microphone_device;
  const micList = microphones ?? [];
  const micDevices = micList.filter((name) => name.trim().length > 0 && name !== "Default microphone");
  const micOptions: SelectOption[] = [
    { value: "", label: t("voice.microphone.default") },
    ...micDevices.map((name) => ({ value: name, label: name })),
  ];
  if (micValue && !micOptions.some((option) => option.value === micValue)) {
    micOptions.push({ value: micValue, label: micValue });
  }
  const micDisabled = microphones === null || micDevices.length === 0;

  const vadLabel = t(`voice.vad.${vadMood(voice.vad_threshold)}`);

  return (
    <div className="space-y-5">
      <SettingsCard
        icon={AudioLines}
        title={t("voice.engine.title")}
        description={t("voice.engine.description")}
      >
        <div
          role="radiogroup"
          aria-label={t("voice.engine.title")}
          className="grid gap-3 sm:grid-cols-2"
        >
          {STT_ENGINES.map((kind) => {
            const Icon = ENGINE_ICONS[kind];
            const selected = engine === kind;
            return (
              <button
                key={kind}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() =>
                  update((draft) => {
                    draft.voice.engine = kind;
                  })
                }
                className={cn(
                  "group flex h-full flex-col gap-2 rounded-xl border p-3.5 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
                  selected
                    ? "border-accent-border bg-accent-soft shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                    : "border-line-strong bg-raised hover:border-line-bright hover:bg-hover",
                )}
              >
                <span className="flex w-full items-center gap-2.5">
                  <span
                    aria-hidden="true"
                    className={cn(
                      "grid size-8 shrink-0 place-items-center rounded-lg border transition-colors",
                      selected
                        ? "border-accent-border bg-accent text-on-accent"
                        : "border-line-strong bg-surface text-secondary group-hover:text-primary",
                    )}
                  >
                    <Icon className="size-4" />
                  </span>
                  <span className="min-w-0 flex-1 text-sm font-semibold text-primary">
                    {t(`voice.engines.${kind}.name`)}
                  </span>
                  {kind === "local-gpu" ? (
                    <Badge variant="accent">{t("common.recommended")}</Badge>
                  ) : null}
                  <SelectedMark selected={selected} />
                </span>
                <span className="text-[13px] leading-relaxed text-muted">
                  {t(`voice.engines.${kind}.description`)}
                </span>
              </button>
            );
          })}
        </div>
      </SettingsCard>

      <SettingsCard
        icon={SlidersHorizontal}
        title={t("voice.settings.title")}
        description={t("voice.settings.description")}
        action={
          <Button
            variant={testActive ? "danger-soft" : "secondary"}
            size="sm"
            onClick={() => void runTest()}
            disabled={testActionPending || testTranscribing}
          >
            {testTranscribing ? (
              <Loader2 aria-hidden="true" className="pilot-anim-spin" />
            ) : testActive ? (
              <Square aria-hidden="true" />
            ) : (
              <Activity aria-hidden="true" />
            )}
            {testTranscribing
              ? t("voice.test.transcribing")
              : testActive
                ? t("voice.test.stop")
                : t("voice.test.button")}
          </Button>
        }
      >
        <div className="grid gap-x-5 gap-y-4 sm:grid-cols-2">
          {isLocal ? (
            <>
              <Field
                label={t("voice.localModel.label")}
                hint={t("voice.localModel.hint")}
                htmlFor="voice-local-model"
              >
                <Select
                  id="voice-local-model"
                  value={voice.local_model}
                  options={[
                    { value: "small", label: t("voice.localModel.small") },
                    { value: "medium", label: t("voice.localModel.medium") },
                    { value: "large-v3-turbo", label: t("voice.localModel.large") },
                  ]}
                  onChange={(event) =>
                    update((draft) => {
                      draft.voice.local_model = event.target.value as PilotConfig["voice"]["local_model"];
                    })
                  }
                />
              </Field>
              <Field
                label={t("voice.device.label")}
                hint={t("voice.device.hint")}
                htmlFor="voice-device"
              >
                <Select
                  id="voice-device"
                  value={voice.local_device}
                  options={[
                    { value: "auto", label: t("voice.device.auto") },
                    { value: "cuda", label: t("voice.device.cuda") },
                    { value: "cpu", label: t("voice.device.cpu") },
                  ]}
                  onChange={(event) =>
                    update((draft) => {
                      draft.voice.local_device = event.target.value as PilotConfig["voice"]["local_device"];
                    })
                  }
                />
              </Field>
              {languageField}
            </>
          ) : null}

          {isNative ? (
            <>
              <div className="sm:col-span-2">
                <Notice tone="info" icon={Box}>
                  {t("voice.nativeNote")}
                </Notice>
              </div>
              {languageField}
            </>
          ) : null}

          {isCloudHttp ? (
            <>
              <Field
                label={t("voice.cloudHttp.baseUrl.label")}
                hint={t("voice.cloudHttp.baseUrl.hint")}
                htmlFor="voice-http-url"
              >
                <Input
                  id="voice-http-url"
                  type="url"
                  value={voice.cloud_http_base_url}
                  placeholder={t("voice.cloudHttp.baseUrl.placeholder")}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(event) =>
                    update((draft) => {
                      draft.voice.cloud_http_base_url = event.target.value;
                    })
                  }
                />
              </Field>
              <Field label={t("voice.cloudHttp.model.label")} htmlFor="voice-http-model">
                <Input
                  id="voice-http-model"
                  value={voice.cloud_http_model}
                  placeholder={t("voice.cloudHttp.model.placeholder")}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(event) =>
                    update((draft) => {
                      draft.voice.cloud_http_model = event.target.value;
                    })
                  }
                />
              </Field>
              <div className="sm:col-span-2">
                <SecretField secretKey="stt_cloud_http_api_key" label={t("secrets.keys.sttCloudHttp")} />
              </div>
              {languageField}
            </>
          ) : null}

          {isCloudStream ? (
            <>
              {streamFields}
              {languageField}
            </>
          ) : null}

          {isHybrid ? (
            <>
              <Field
                label={t("voice.hybrid.finalEngine.label")}
                hint={t("voice.hybrid.finalEngine.hint")}
                htmlFor="voice-hybrid-final"
              >
                <Select
                  id="voice-hybrid-final"
                  value={voice.hybrid_final_engine}
                  options={hybridFinalOptions}
                  onChange={(event) =>
                    update((draft) => {
                      draft.voice.hybrid_final_engine = event.target.value as SttEngineKind;
                    })
                  }
                />
              </Field>
              {languageField}
              <div className="sm:col-span-2 mt-1 flex items-center gap-2 text-xs font-semibold uppercase tracking-[0.08em] text-muted">
                <Radio className="size-3.5" aria-hidden="true" />
                {t("voice.hybrid.streamLabel")}
              </div>
              {streamFields}
            </>
          ) : null}
        </div>

        <div className="mt-5">
          <SttTestPanel snapshot={sttTest} />
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Mic}
        title={t("voice.activation.title")}
        description={t("voice.activation.description")}
      >
        <div className="divide-y divide-line">
          <ToggleRow
            title={t("voice.handsFree.title")}
            description={t("voice.handsFree.description")}
            checked={voice.hands_free}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.voice.hands_free = checked;
              })
            }
          />
          <div className="flex flex-col gap-2.5 py-3.5">
            <div>
              <label
                htmlFor="voice-ptt"
                className="text-sm font-medium text-primary"
              >
                {t("voice.pushToTalk.title")}
              </label>
              <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
                {t("voice.pushToTalk.description")}
              </p>
            </div>
            <HotkeyInput
              id="voice-ptt"
              value={voice.push_to_talk_key}
              onChange={(next) =>
                update((draft) => {
                  draft.voice.push_to_talk_key = next;
                })
              }
              placeholder={t("voice.pushToTalk.placeholder")}
              capturingLabel={t("voice.pushToTalk.capturing")}
              clearLabel={t("voice.pushToTalk.clear")}
              describedBy={hotkeyDescId}
            />
            <p id={hotkeyDescId} className="text-xs leading-relaxed text-muted">
              {t("voice.pushToTalk.hint")}
            </p>
          </div>
          <ToggleRow
            title={t("voice.streamingPartials.title")}
            description={t("voice.streamingPartials.description")}
            checked={voice.streaming_partials}
            onCheckedChange={(checked) =>
              update((draft) => {
                draft.voice.streaming_partials = checked;
              })
            }
          />
          <div className="space-y-5 py-3.5">
            <div>
              <div className="flex items-center justify-between gap-3">
                <label htmlFor="voice-vad" className="text-sm font-medium text-primary">
                  {t("voice.vad.title")}
                </label>
                <span className="rounded-full border border-line-strong bg-raised px-2.5 py-0.5 font-mono text-xs text-secondary">
                  {voice.vad_threshold.toFixed(3)}
                  <span className="ml-1.5 font-sans text-muted">· {vadLabel}</span>
                </span>
              </div>
              <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
                {t("voice.vad.description")}
              </p>
              <div className="mt-2.5 max-w-md">
                <Slider
                  id="voice-vad"
                  aria-label={t("voice.vad.title")}
                  aria-valuetext={`${voice.vad_threshold.toFixed(3)} (${vadLabel})`}
                  min={0.001}
                  max={0.1}
                  step={0.001}
                  value={voice.vad_threshold}
                  onChange={(next) =>
                    update((draft) => {
                      draft.voice.vad_threshold = Math.round(next * 1000) / 1000;
                    })
                  }
                />
                <div className="mt-0.5 flex justify-between font-mono text-[11px] text-faint">
                  <span>0.001</span>
                  <span>0.100</span>
                </div>
              </div>
            </div>

            <div>
              <div className="flex items-center justify-between gap-3">
                <label htmlFor="voice-silence" className="text-sm font-medium text-primary">
                  {t("voice.silence.title")}
                </label>
                <span className="rounded-full border border-line-strong bg-raised px-2.5 py-0.5 font-mono text-xs text-secondary">
                  {t("voice.silence.value", { value: voice.silence_ms })}
                </span>
              </div>
              <p className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
                {t("voice.silence.description")}
              </p>
              <div className="mt-2.5 max-w-md">
                <Slider
                  id="voice-silence"
                  aria-label={t("voice.silence.title")}
                  aria-valuetext={t("voice.silence.value", { value: voice.silence_ms })}
                  min={300}
                  max={2000}
                  step={50}
                  value={voice.silence_ms}
                  onChange={(next) =>
                    update((draft) => {
                      draft.voice.silence_ms = next;
                    })
                  }
                />
                <div className="mt-0.5 flex justify-between font-mono text-[11px] text-faint">
                  <span>300 ms</span>
                  <span>2000 ms</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        icon={Volume2}
        title={t("voice.microphone.title")}
        description={t("voice.microphone.description")}
      >
        <Field label={t("voice.microphone.label")} htmlFor="voice-microphone" className="max-w-md">
          <Select
            id="voice-microphone"
            value={micValue}
            disabled={micDisabled}
            options={
              microphones === null
                ? [{ value: "", label: t("voice.microphone.loading") }]
                : micOptions
            }
            onChange={(event) =>
              update((draft) => {
                draft.voice.microphone_device = event.target.value;
              })
            }
          />
        </Field>
        {microphones !== null && micDevices.length === 0 ? (
          <p className="mt-2 text-xs leading-relaxed text-muted">{t("voice.microphone.fallback")}</p>
        ) : null}
      </SettingsCard>
    </div>
  );
}
