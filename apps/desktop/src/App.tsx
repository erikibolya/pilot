import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Loader2, RotateCw, TriangleAlert, WifiOff } from "lucide-react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { backend, errorMessage } from "./lib/backend";
import { normalizeConfig } from "./lib/defaults";
import { applyThemeToDocument, subscribeSystemTheme } from "./lib/theme";
import { cn } from "./lib/cn";
import {
  APP_VERSION,
  cloneConfig,
  type AppInfo,
  type PilotConfig,
  type StatusSnapshot,
} from "./lib/types";
import { I18nProvider, translate, useI18n, type TranslationKey } from "./i18n";
import { Sidebar, type SectionId } from "./components/sidebar";
import { PilotMark } from "./components/pilot-mark";
import { OnboardingOverlay } from "./components/onboarding";
import { Button } from "./components/ui";
import { GeneralPage } from "./pages/general";
import { VoicePage } from "./pages/voice";
import { BrainPage } from "./pages/brain";
import { MemoryPage } from "./pages/memory";
import { AutomationsPage } from "./pages/automations";
import { McpPage } from "./pages/mcp";
import { AutonomyPage } from "./pages/autonomy";
import { AppearancePage } from "./pages/appearance";
import { DebugPage } from "./pages/debug";
import { AboutPage } from "./pages/about";

const SAVE_DEBOUNCE_MS = 200;

type SaveState = "idle" | "saving" | "saved" | "error";

const HEADER_KEYS: Record<SectionId, { title: TranslationKey; subtitle: TranslationKey }> = {
  general: { title: "header.general.title", subtitle: "header.general.subtitle" },
  voice: { title: "header.voice.title", subtitle: "header.voice.subtitle" },
  brain: { title: "header.brain.title", subtitle: "header.brain.subtitle" },
  memory: { title: "header.memory.title", subtitle: "header.memory.subtitle" },
  automations: { title: "header.automations.title", subtitle: "header.automations.subtitle" },
  mcp: { title: "header.mcp.title", subtitle: "header.mcp.subtitle" },
  autonomy: { title: "header.autonomy.title", subtitle: "header.autonomy.subtitle" },
  appearance: { title: "header.appearance.title", subtitle: "header.appearance.subtitle" },
  debug: { title: "header.debug.title", subtitle: "header.debug.subtitle" },
  about: { title: "header.about.title", subtitle: "header.about.subtitle" },
};

/* -------------------------------------------------------------------------- */
/* Root                                                                       */
/* -------------------------------------------------------------------------- */

export function App() {
  const [initialConfig, setInitialConfig] = useState<PilotConfig | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoadError(null);
    backend
      .getConfig()
      .then((raw) => {
        if (cancelled) return;
        setInitialConfig(normalizeConfig(raw));
      })
      .catch((error) => {
        if (!cancelled) setLoadError(errorMessage(error));
      });
    return () => {
      cancelled = true;
    };
  }, [loadAttempt]);

  if (!initialConfig) {
    return (
      <I18nProvider language="en">
        <BootScreen error={loadError} onRetry={() => setLoadAttempt((attempt) => attempt + 1)} />
      </I18nProvider>
    );
  }

  return <SettingsShell initialConfig={initialConfig} />;
}

/* -------------------------------------------------------------------------- */
/* Settings shell (owns config, optimistic auto-save, theme and status)       */
/* -------------------------------------------------------------------------- */

function SettingsShell({ initialConfig }: { initialConfig: PilotConfig }) {
  const [config, setConfig] = useState<PilotConfig>(initialConfig);
  const configRef = useRef<PilotConfig>(initialConfig);

  const [saveState, setSaveState] = useState<SaveState>("idle");
  const [saveError, setSaveError] = useState<string | null>(null);
  const saveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingRef = useRef<PilotConfig | null>(null);
  const inflightRef = useRef<Promise<void> | null>(null);
  const seqRef = useRef(0);

  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [status, setStatus] = useState<StatusSnapshot | null>(null);
  const statusRef = useRef<StatusSnapshot | null>(null);
  const [section, setSection] = useState<SectionId>("general");
  const [pendingCheckId, setPendingCheckId] = useState<number | null>(null);
  const checkCounter = useRef(0);
  const startupCheckDone = useRef(false);
  const [listeningBusy, setListeningBusy] = useState(false);
  const [listeningError, setListeningError] = useState<string | null>(null);
  const [systemTick, setSystemTick] = useState(0);

  const language = config.general.language;
  const themePreference = config.appearance.theme;
  const accent = config.appearance.accent;

  /* Theme + language + document title */
  useEffect(() => {
    applyThemeToDocument(themePreference, accent, language);
  }, [themePreference, accent, language, systemTick]);

  useEffect(() => {
    if (themePreference !== "system") return undefined;
    return subscribeSystemTheme(() => setSystemTick((tick) => tick + 1));
  }, [themePreference]);

  useEffect(() => {
    document.title = translate(language, "app.settings");
  }, [language]);

  /* Startup update check: once per app launch when enabled in config. */
  useEffect(() => {
    if (startupCheckDone.current) return;
    startupCheckDone.current = true;
    if (initialConfig.general.check_updates_on_start) {
      checkCounter.current += 1;
      setPendingCheckId(checkCounter.current);
    }
  }, [initialConfig]);

  /* Persistence: optimistic state + debounced save_config */
  const persist = useCallback(async (target: PilotConfig) => {
    const seq = ++seqRef.current;
    setSaveState("saving");
    setSaveError(null);
    const run = (async () => {
      try {
        const normalized = normalizeConfig(await backend.saveConfig(target));
        if (seq !== seqRef.current) return;
        if (configRef.current === target) {
          configRef.current = normalized;
          setConfig(normalized);
        }
        setSaveState("saved");
      } catch (error) {
        if (seq !== seqRef.current) return;
        setSaveError(errorMessage(error));
        setSaveState("error");
      }
    })();
    inflightRef.current = run;
    try {
      await run;
    } finally {
      if (inflightRef.current === run) inflightRef.current = null;
    }
  }, []);

  /**
   * Forces any debounced or in-flight save to finish before an action that
   * depends on the persisted config (for example the Voice live STT test).
   */
  const flushSave = useCallback(async () => {
    if (saveTimer.current) {
      clearTimeout(saveTimer.current);
      saveTimer.current = null;
    }
    const target = pendingRef.current;
    pendingRef.current = null;
    if (target) await persist(target);
    if (inflightRef.current) await inflightRef.current;
  }, [persist]);

  const queueSave = useCallback(
    (next: PilotConfig) => {
      pendingRef.current = next;
      setSaveState("saving");
      setSaveError(null);
      if (saveTimer.current) clearTimeout(saveTimer.current);
      saveTimer.current = setTimeout(() => {
        saveTimer.current = null;
        pendingRef.current = null;
        void persist(next);
      }, SAVE_DEBOUNCE_MS);
    },
    [persist],
  );

  const update = useCallback(
    (mutator: (draft: PilotConfig) => void) => {
      const next = cloneConfig(configRef.current);
      mutator(next);
      configRef.current = next;
      setConfig(next);
      queueSave(next);
    },
    [queueSave],
  );

  const retrySave = useCallback(() => {
    if (saveTimer.current) {
      clearTimeout(saveTimer.current);
      saveTimer.current = null;
    }
    pendingRef.current = null;
    void persist(configRef.current);
  }, [persist]);

  const applyStatus = useCallback((snapshot: StatusSnapshot) => {
    statusRef.current = snapshot;
    setStatus(snapshot);
  }, []);

  /**
   * First-run consent: persist consent flags immediately (cancelling any
   * pending debounced save), optionally arm the runtime with set_listening,
   * and only then reveal the settings shell. Errors propagate to the overlay
   * so they can be shown inline without dismissing the gate.
   */
  const completeOnboarding = useCallback(
    async (enableListening: boolean) => {
      if (saveTimer.current) {
        clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
      pendingRef.current = null;

      const next = cloneConfig(configRef.current);
      next.general.consent_given = true;
      next.general.onboarding_completed = true;

      const seq = ++seqRef.current;
      setSaveState("saving");
      setSaveError(null);
      setListeningError(null);

      try {
        const saved = normalizeConfig(await backend.saveConfig(next));
        let snapshot: StatusSnapshot | null = null;
        if (enableListening) {
          snapshot = await backend.setListening(true);
        }
        if (seq !== seqRef.current) return;
        configRef.current = saved;
        setConfig(saved);
        if (snapshot) applyStatus(snapshot);
        setSaveState("saved");
      } catch (error) {
        if (seq === seqRef.current) {
          setSaveError(errorMessage(error));
          setSaveState("error");
        }
        throw error;
      }
    },
    [applyStatus],
  );

  // Flush a still-pending debounce when the shell unmounts.
  useEffect(
    () => () => {
      if (saveTimer.current) {
        clearTimeout(saveTimer.current);
        saveTimer.current = null;
        const target = pendingRef.current;
        if (target) {
          void backend.saveConfig(target).catch(() => undefined);
        }
      }
    },
    [],
  );

  /* App info, runtime status and shell events */
  const handleCheckHandled = useCallback(() => setPendingCheckId(null), []);

  useEffect(() => {
    let cancelled = false;
    backend
      .getAppInfo()
      .then((info) => {
        if (!cancelled) setAppInfo(info);
      })
      .catch(() => undefined);
    backend
      .getStatus()
      .then((snapshot) => {
        if (!cancelled) applyStatus(snapshot);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [applyStatus]);

  useEffect(() => {
    let cancelled = false;
    const unsubscribers: UnlistenFn[] = [];
    const register = (promise: Promise<UnlistenFn>) => {
      promise
        .then((unlisten) => {
          if (cancelled) unlisten();
          else unsubscribers.push(unlisten);
        })
        .catch(() => undefined);
    };
    register(
      backend.onStatus((snapshot) => {
        if (!cancelled) applyStatus(snapshot);
      }),
    );
    register(
      backend.onToggleListening(() => {
        backend
          .getStatus()
          .then((snapshot) => {
            if (!cancelled) applyStatus(snapshot);
          })
          .catch(() => undefined);
      }),
    );
    register(
      backend.onCheckUpdates(() => {
        if (cancelled) return;
        setSection("general");
        checkCounter.current += 1;
        setPendingCheckId(checkCounter.current);
      }),
    );
    register(
      backend.onOverlayLayout((layout) => {
        if (cancelled) return;
        // The runtime already persisted the dragged layout; update local state
        // without scheduling another save_config.
        const next = cloneConfig(configRef.current);
        next.appearance.overlays = layout;
        configRef.current = next;
        setConfig(next);
      }),
    );
    return () => {
      cancelled = true;
      for (const unlisten of unsubscribers) unlisten();
    };
  }, [applyStatus]);

  const toggleListening = useCallback(async () => {
    const current = statusRef.current?.status;
    // Active work states (transcribing/thinking/acting) still have listening
    // enabled; only idle/error mean Pilot is paused.
    const currentlyListening = current !== undefined && current !== "idle" && current !== "error";
    setListeningBusy(true);
    setListeningError(null);
    try {
      const snapshot = await backend.setListening(!currentlyListening);
      applyStatus(snapshot);
    } catch (error) {
      setListeningError(errorMessage(error));
    } finally {
      setListeningBusy(false);
    }
  }, [applyStatus]);

  const onboardingOpen = !config.general.consent_given;

  return (
    <I18nProvider language={language}>
      <div className="relative flex h-full w-full overflow-hidden bg-canvas text-primary">
        <div
          className={cn(
            "flex h-full min-h-0 w-full min-w-0",
            onboardingOpen && "pointer-events-none select-none",
          )}
          inert={onboardingOpen ? true : undefined}
          aria-hidden={onboardingOpen ? true : undefined}
          data-testid="app-shell"
        >
          <Sidebar
            section={section}
            onNavigate={(next) => {
              if (configRef.current.general.consent_given) setSection(next);
            }}
            status={status}
            version={appInfo?.version ?? APP_VERSION}
            listeningBusy={listeningBusy}
            listeningError={listeningError}
            onToggleListening={() => {
              if (configRef.current.general.consent_given) void toggleListening();
            }}
          />
          <MainArea
            section={section}
            config={config}
            update={update}
            appInfo={appInfo}
            pendingCheckId={pendingCheckId}
            onCheckHandled={handleCheckHandled}
            saveState={saveState}
            saveError={saveError}
            onRetrySave={retrySave}
            flushSave={flushSave}
          />
        </div>
        {onboardingOpen ? (
          <OnboardingOverlay
            language={language}
            onLanguageChange={(nextLanguage) =>
              update((draft) => {
                draft.general.language = nextLanguage;
              })
            }
            onAccept={() => completeOnboarding(true)}
            onKeepPaused={() => completeOnboarding(false)}
          />
        ) : null}
      </div>
    </I18nProvider>
  );
}

/* -------------------------------------------------------------------------- */
/* Main content area                                                          */
/* -------------------------------------------------------------------------- */

interface MainAreaProps {
  section: SectionId;
  config: PilotConfig;
  update: (mutator: (draft: PilotConfig) => void) => void;
  appInfo: AppInfo | null;
  pendingCheckId: number | null;
  onCheckHandled: () => void;
  saveState: SaveState;
  saveError: string | null;
  onRetrySave: () => void;
  flushSave: () => Promise<void>;
}

function MainArea({
  section,
  config,
  update,
  appInfo,
  pendingCheckId,
  onCheckHandled,
  saveState,
  saveError,
  onRetrySave,
  flushSave,
}: MainAreaProps) {
  const { t } = useI18n();
  const header = HEADER_KEYS[section];
  const currentVersion = appInfo?.version ?? APP_VERSION;

  return (
    <main className="pilot-main-glow relative flex min-w-0 flex-1 flex-col">
      <header className="relative z-10 flex items-center justify-between gap-4 border-b border-line bg-canvas/85 px-7 py-5 backdrop-blur-xl sm:px-8">
        <div className="min-w-0">
          <h1 className="text-[22px] font-semibold leading-tight tracking-[-0.02em] text-primary">
            {t(header.title)}
          </h1>
          <p className="mt-1 text-[13px] leading-relaxed text-muted">{t(header.subtitle)}</p>
        </div>
        <div className="flex shrink-0 items-center">
          <SaveIndicator state={saveState} error={saveError} onRetry={onRetrySave} />
        </div>
      </header>

      <div className="pilot-scroll relative flex-1">
        <div className="mx-auto w-full max-w-[880px] px-6 pb-14 pt-7 sm:px-8">
          <div key={section} className="pilot-anim-in">
            {section === "general" ? (
              <GeneralPage
                config={config}
                update={update}
                currentVersion={currentVersion}
                pendingCheckId={pendingCheckId}
                onCheckHandled={onCheckHandled}
              />
            ) : null}
            {section === "voice" ? (
              <VoicePage config={config} update={update} flushSave={flushSave} />
            ) : null}
            {section === "brain" ? <BrainPage config={config} update={update} /> : null}
            {section === "memory" ? <MemoryPage config={config} update={update} /> : null}
            {section === "automations" ? (
              <AutomationsPage config={config} update={update} />
            ) : null}
            {section === "mcp" ? <McpPage config={config} update={update} /> : null}
            {section === "autonomy" ? <AutonomyPage config={config} update={update} /> : null}
            {section === "appearance" ? <AppearancePage config={config} update={update} /> : null}
            {section === "debug" ? <DebugPage config={config} update={update} /> : null}
            {section === "about" ? (
              <AboutPage
                config={config}
                update={update}
                appInfo={appInfo}
                currentVersion={currentVersion}
              />
            ) : null}
          </div>
        </div>
      </div>
    </main>
  );
}

/* -------------------------------------------------------------------------- */
/* Save indicator                                                             */
/* -------------------------------------------------------------------------- */

function SaveIndicator({
  state,
  error,
  onRetry,
}: {
  state: SaveState;
  error: string | null;
  onRetry: () => void;
}) {
  const { t } = useI18n();
  if (state === "idle") return null;

  if (state === "saving") {
    return (
      <span
        role="status"
        data-testid="save-state"
        data-state="saving"
        className="inline-flex items-center gap-1.5 rounded-full border border-line-strong bg-surface/80 px-2.5 py-1 text-xs font-medium text-muted"
      >
        <Loader2 aria-hidden="true" className="size-3.5 pilot-anim-spin" />
        {t("save.saving")}
      </span>
    );
  }

  if (state === "saved") {
    return (
      <span
        role="status"
        data-testid="save-state"
        data-state="saved"
        className="pilot-anim-in inline-flex items-center gap-1.5 rounded-full border border-success-border bg-success-bg px-2.5 py-1 text-xs font-semibold text-success"
      >
        <Check aria-hidden="true" className="size-3.5" strokeWidth={3} />
        {t("save.saved")}
      </span>
    );
  }

  return (
    <div
      role="alert"
      data-testid="save-state"
      data-state="error"
      className="flex flex-wrap items-center justify-end gap-2 rounded-full border border-danger-border bg-danger-bg px-2.5 py-1 text-xs font-medium text-danger"
    >
      <TriangleAlert aria-hidden="true" className="size-3.5 shrink-0" />
      <span title={error ?? undefined}>{t("save.error")}</span>
      <button
        type="button"
        onClick={onRetry}
        className="inline-flex items-center gap-1 rounded-full px-1.5 py-0.5 font-semibold underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      >
        <RotateCw aria-hidden="true" className="size-3" />
        {t("save.retry")}
      </button>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Boot / load-error screen                                                   */
/* -------------------------------------------------------------------------- */

function BootScreen({ error, onRetry }: { error: string | null; onRetry: () => void }) {
  const { t } = useI18n();
  return (
    <div className="pilot-main-glow flex h-full w-full items-center justify-center bg-canvas p-8 text-primary">
      {error ? (
        <div className="pilot-card w-full max-w-md p-6 text-center">
          <span
            aria-hidden="true"
            className="mx-auto grid size-12 place-items-center rounded-2xl border border-danger-border bg-danger-bg text-danger"
          >
            <WifiOff className="size-5" />
          </span>
          <h1 className="mt-4 text-lg font-semibold tracking-[-0.01em] text-primary">
            {t("save.loadError")}
          </h1>
          <p className="mt-1.5 text-[13px] leading-relaxed text-muted">{t("save.loadErrorHint")}</p>
          <p className="mt-2 break-words font-mono text-xs text-danger">{error}</p>
          <Button variant="primary" className="mt-5" onClick={onRetry}>
            <RotateCw aria-hidden="true" />
            {t("save.retryLoad")}
          </Button>
        </div>
      ) : (
        <div className="flex flex-col items-center gap-4" role="status">
          <PilotMark className="pilot-anim-orb size-12" />
          <p className="text-[13px] text-muted">{t("save.loading")}</p>
        </div>
      )}
    </div>
  );
}

export default App;
