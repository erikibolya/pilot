/**
 * Typed bridge between the React UI and the Tauri v2 shell.
 *
 * Inside Tauri every call goes through `invoke(...)` and events arrive over
 * `listen(...)`. In a plain browser (or vitest/jsdom) `isTauriRuntime()` is
 * false and a localStorage-backed mock implementing the exact same command
 * surface is used, so the Settings UI is fully usable standalone.
 */

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { createDefaultConfig, createIdleSttTest, normalizeConfig } from "./defaults";
import {
  APP_VERSION,
  README_URL,
  RELEASES_URL,
  STT_ENGINES,
  cloneConfig,
  isValidSecretKey,
  type AppearanceConfig,
  type AppInfo,
  type DebugTraceInfo,
  type KnowledgeEntry,
  type OverlayLayoutConfig,
  type PilotConfig,
  type StatusSnapshot,
  type SttTestSnapshot,
  type UpdateCheckResult,
} from "./types";

export const EVENTS = {
  status: "pilot://status",
  transcript: "pilot://transcript",
  reply: "pilot://reply",
  update: "pilot://update",
  toggleListening: "pilot://toggle-listening",
  checkUpdates: "pilot://check-updates",
  sttTest: "pilot://stt-test",
  overlayLayout: "pilot://overlay-layout",
} as const;

export interface ToggleListeningPayload {
  enabled?: boolean;
}

export interface PilotBackend {
  readonly kind: "tauri" | "mock";
  getConfig(): Promise<PilotConfig>;
  saveConfig(config: PilotConfig): Promise<PilotConfig>;
  setSecret(key: string, value: string): Promise<void>;
  secretExists(key: string): Promise<boolean>;
  deleteSecret(key: string): Promise<void>;
  checkUpdate(): Promise<UpdateCheckResult>;
  installUpdate(): Promise<string>;
  getStatus(): Promise<StatusSnapshot>;
  setListening(enabled: boolean): Promise<StatusSnapshot>;
  testBrain(spec: string): Promise<string>;
  getSttTest(): Promise<SttTestSnapshot>;
  startSttTest(): Promise<SttTestSnapshot>;
  stopSttTest(): Promise<SttTestSnapshot>;
  listMicrophones(): Promise<string[]>;
  getAppInfo(): Promise<AppInfo>;
  getKnowledge(): Promise<KnowledgeEntry[]>;
  addKnowledgeEntry(topic: string, text: string): Promise<KnowledgeEntry[]>;
  deleteKnowledgeEntry(id: number): Promise<KnowledgeEntry[]>;
  clearKnowledge(): Promise<KnowledgeEntry[]>;
  openConfigFolder(): Promise<void>;
  openUrl(url: string): Promise<void>;
  diagnostics(): Promise<string[]>;
  getAuditLog(): Promise<string[]>;
  listDebugTraces(): Promise<DebugTraceInfo[]>;
  getDebugReport(traceId: string | null, note: string): Promise<string>;
  openDebugFolder(): Promise<string>;
  getOverlayEditor(): Promise<boolean>;
  startOverlayEditor(): Promise<void>;
  stopOverlayEditor(): Promise<void>;
  updateOverlayPreview(appearance: AppearanceConfig): Promise<void>;
  onStatus(handler: (snapshot: StatusSnapshot) => void): Promise<UnlistenFn>;
  onToggleListening(handler: (payload: ToggleListeningPayload) => void): Promise<UnlistenFn>;
  onCheckUpdates(handler: () => void): Promise<UnlistenFn>;
  onSttTest(handler: (snapshot: SttTestSnapshot) => void): Promise<UnlistenFn>;
  onOverlayLayout(handler: (layout: OverlayLayoutConfig) => void): Promise<UnlistenFn>;
}

export function isTauriRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const candidate = (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  return typeof candidate === "object" && candidate !== null;
}

/* -------------------------------------------------------------------------- */
/* Tauri backend                                                              */
/* -------------------------------------------------------------------------- */

export class TauriBackend implements PilotBackend {
  readonly kind = "tauri" as const;

  getConfig(): Promise<PilotConfig> {
    return invoke<PilotConfig>("get_config").then(normalizeConfig);
  }

  saveConfig(config: PilotConfig): Promise<PilotConfig> {
    return invoke<PilotConfig>("save_config", { config }).then(normalizeConfig);
  }

  setSecret(key: string, value: string): Promise<void> {
    return invoke<void>("set_secret", { key, value });
  }

  secretExists(key: string): Promise<boolean> {
    return invoke<boolean>("secret_exists", { key });
  }

  deleteSecret(key: string): Promise<void> {
    return invoke<void>("delete_secret", { key });
  }

  checkUpdate(): Promise<UpdateCheckResult> {
    return invoke<UpdateCheckResult>("check_update");
  }

  installUpdate(): Promise<string> {
    return invoke<string>("install_update");
  }

  getStatus(): Promise<StatusSnapshot> {
    return invoke<StatusSnapshot>("get_status");
  }

  setListening(enabled: boolean): Promise<StatusSnapshot> {
    return invoke<StatusSnapshot>("set_listening", { enabled });
  }

  testBrain(spec: string): Promise<string> {
    return invoke<string>("test_brain", { spec });
  }

  getSttTest(): Promise<SttTestSnapshot> {
    return invoke<SttTestSnapshot>("get_stt_test");
  }

  startSttTest(): Promise<SttTestSnapshot> {
    return invoke<SttTestSnapshot>("start_stt_test");
  }

  stopSttTest(): Promise<SttTestSnapshot> {
    return invoke<SttTestSnapshot>("stop_stt_test");
  }

  listMicrophones(): Promise<string[]> {
    return invoke<string[]>("list_microphones");
  }

  getAppInfo(): Promise<AppInfo> {
    return invoke<AppInfo>("get_app_info");
  }

  getKnowledge(): Promise<KnowledgeEntry[]> {
    return invoke<KnowledgeEntry[]>("get_knowledge");
  }

  addKnowledgeEntry(topic: string, text: string): Promise<KnowledgeEntry[]> {
    return invoke<KnowledgeEntry[]>("add_knowledge_entry", { topic, text });
  }

  deleteKnowledgeEntry(id: number): Promise<KnowledgeEntry[]> {
    return invoke<KnowledgeEntry[]>("delete_knowledge_entry", { id });
  }

  clearKnowledge(): Promise<KnowledgeEntry[]> {
    return invoke<KnowledgeEntry[]>("clear_knowledge");
  }

  openConfigFolder(): Promise<void> {
    return invoke<void>("open_config_folder");
  }

  openUrl(url: string): Promise<void> {
    return invoke<void>("open_url", { url });
  }

  diagnostics(): Promise<string[]> {
    return invoke<string[]>("diagnostics");
  }

  getAuditLog(): Promise<string[]> {
    return invoke<string[]>("get_audit_log");
  }

  listDebugTraces(): Promise<DebugTraceInfo[]> {
    return invoke<DebugTraceInfo[]>("list_debug_traces");
  }

  getDebugReport(traceId: string | null, note: string): Promise<string> {
    return invoke<string>("get_debug_report", { traceId, note });
  }

  openDebugFolder(): Promise<string> {
    return invoke<string>("open_debug_folder");
  }

  getOverlayEditor(): Promise<boolean> {
    return invoke<boolean>("get_overlay_editor");
  }

  startOverlayEditor(): Promise<void> {
    return invoke<void>("start_overlay_editor");
  }

  stopOverlayEditor(): Promise<void> {
    return invoke<void>("stop_overlay_editor");
  }

  updateOverlayPreview(appearance: AppearanceConfig): Promise<void> {
    return invoke<void>("update_overlay_preview", { appearance });
  }

  onStatus(handler: (snapshot: StatusSnapshot) => void): Promise<UnlistenFn> {
    return listen<StatusSnapshot>(EVENTS.status, (event) => handler(event.payload));
  }

  onToggleListening(handler: (payload: ToggleListeningPayload) => void): Promise<UnlistenFn> {
    return listen<ToggleListeningPayload>(EVENTS.toggleListening, (event) =>
      handler(event.payload ?? {}),
    );
  }

  onCheckUpdates(handler: () => void): Promise<UnlistenFn> {
    return listen(EVENTS.checkUpdates, () => handler());
  }

  onSttTest(handler: (snapshot: SttTestSnapshot) => void): Promise<UnlistenFn> {
    return listen<SttTestSnapshot>(EVENTS.sttTest, (event) => handler(event.payload));
  }

  onOverlayLayout(handler: (layout: OverlayLayoutConfig) => void): Promise<UnlistenFn> {
    return listen<OverlayLayoutConfig>(EVENTS.overlayLayout, (event) => handler(event.payload));
  }
}

/* -------------------------------------------------------------------------- */
/* Browser / vitest mock backend                                              */
/* -------------------------------------------------------------------------- */

const MOCK_STORAGE_KEY = "pilot.desktop.mock.v1";
const MOCK_BRAIN_RELEASE = {
  version: "0.3.0",
  tag: "v0.3.0",
  name: "Pilot 0.3.0",
  notes: [
    "## What's new in 0.3.0 (preview data)",
    "",
    "- Faster local speech recognition with streaming partial transcripts",
    "- New Autonomy presets and per-app notes",
    "- Control frame glow and improved listening pill",
  ].join("\n"),
  html_url: `${RELEASES_URL}/tag/v0.3.0`,
  installer_name: "Pilot-Setup-0.3.0.exe",
};

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

interface MockPersisted {
  config: PilotConfig;
  secrets: string[];
  knowledge?: KnowledgeEntry[];
}

export class MockBackend implements PilotBackend {
  readonly kind = "mock" as const;

  private config: PilotConfig;
  private readonly secrets = new Map<string, string>();
  private listening = false;
  private lastTranscript = "";
  private lastReply = "";
  private sttTest: SttTestSnapshot = createIdleSttTest();
  overlayEditor = false;
  previewAppearance: AppearanceConfig | null = null;
  private debugTraces: DebugTraceInfo[] = [];
  private knowledge: KnowledgeEntry[] = [];
  private nextKnowledgeId = 1;
  private readonly statusHandlers = new Set<(snapshot: StatusSnapshot) => void>();
  private readonly toggleHandlers = new Set<(payload: ToggleListeningPayload) => void>();
  private readonly checkUpdatesHandlers = new Set<() => void>();
  private readonly sttTestHandlers = new Set<(snapshot: SttTestSnapshot) => void>();
  private readonly overlayLayoutHandlers = new Set<(layout: OverlayLayoutConfig) => void>();

  constructor() {
    this.config = createDefaultConfig();
    this.restore();
  }

  /** Clears persisted mock state and resets in-memory values (tests). */
  reset(): void {
    try {
      window.localStorage.removeItem(MOCK_STORAGE_KEY);
    } catch {
      /* storage may be unavailable */
    }
    this.config = createDefaultConfig();
    this.secrets.clear();
    this.listening = false;
    this.lastTranscript = "";
    this.lastReply = "";
    this.sttTest = createIdleSttTest();
    this.overlayEditor = false;
    this.previewAppearance = null;
    this.debugTraces = [];
    this.knowledge = [];
    this.nextKnowledgeId = 1;
  }

  private restore(): void {
    try {
      const raw = window.localStorage.getItem(MOCK_STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw) as Partial<MockPersisted>;
      this.config = normalizeConfig(parsed.config);
      for (const key of parsed.secrets ?? []) {
        if (typeof key === "string" && isValidSecretKey(key)) this.secrets.set(key, "");
      }
      if (Array.isArray(parsed.knowledge)) {
        this.knowledge = parsed.knowledge
          .filter(
            (entry): entry is KnowledgeEntry =>
              !!entry &&
              typeof entry === "object" &&
              typeof entry.id === "number" &&
              typeof entry.topic === "string" &&
              typeof entry.text === "string",
          )
          .map((entry) => ({ ...entry }));
        this.nextKnowledgeId =
          this.knowledge.reduce((max, entry) => Math.max(max, entry.id), 0) + 1;
      }
    } catch {
      this.config = createDefaultConfig();
    }
  }

  private persist(): void {
    try {
      const payload: MockPersisted = {
        config: this.config,
        secrets: [...this.secrets.keys()],
        knowledge: this.knowledge.map((entry) => ({ ...entry })),
      };
      window.localStorage.setItem(MOCK_STORAGE_KEY, JSON.stringify(payload));
    } catch {
      /* storage may be unavailable (private mode) */
    }
  }

  private snapshot(): StatusSnapshot {
    return {
      status: this.listening ? "listening" : "idle",
      detail: this.listening ? "Listening for speech" : "Ready",
      provider: this.config.brain.provider,
      last_transcript: this.lastTranscript,
      last_reply: this.lastReply,
      updated_at: Date.now(),
    };
  }

  private emitStatus(): StatusSnapshot {
    const snapshot = this.snapshot();
    for (const handler of this.statusHandlers) handler(snapshot);
    return snapshot;
  }

  async getConfig(): Promise<PilotConfig> {
    return cloneConfig(this.config);
  }

  async saveConfig(config: PilotConfig): Promise<PilotConfig> {
    this.config = normalizeConfig(config);
    this.persist();
    this.emitStatus();
    return cloneConfig(this.config);
  }

  async setSecret(key: string, value: string): Promise<void> {
    if (!isValidSecretKey(key)) throw new Error(`Invalid secret key: ${key}`);
    if (!value) throw new Error("Secret value must not be empty.");
    this.secrets.set(key, value);
    this.persist();
  }

  async secretExists(key: string): Promise<boolean> {
    return this.secrets.has(key);
  }

  async deleteSecret(key: string): Promise<void> {
    this.secrets.delete(key);
    this.persist();
  }

  async checkUpdate(): Promise<UpdateCheckResult> {
    await delay(20);
    return {
      status: "available",
      current: APP_VERSION,
      latest: MOCK_BRAIN_RELEASE.version,
      release: MOCK_BRAIN_RELEASE,
    };
  }

  async installUpdate(): Promise<string> {
    await delay(40);
    return `Pilot ${MOCK_BRAIN_RELEASE.version} installer finished (browser preview mock).`;
  }

  async getStatus(): Promise<StatusSnapshot> {
    return this.snapshot();
  }

  async setListening(enabled: boolean): Promise<StatusSnapshot> {
    this.listening = enabled;
    const snapshot = this.emitStatus();
    for (const handler of this.toggleHandlers) handler({ enabled });
    return snapshot;
  }

  async testBrain(spec: string): Promise<string> {
    await delay(20);
    const trimmed = spec.trim();
    if (!trimmed || trimmed === "bogus") {
      throw new Error(
        `Unknown provider "${trimmed}". Use auto, fake:demo, opencode:<provider>/<model> or an OpenAI-compatible provider.`,
      );
    }
    if (trimmed === "fake:demo") return "fake:demo (offline demo)";
    if (trimmed === "auto") {
      return "auto: OpenCode is not reachable, fake:demo (offline demo) will be used.";
    }
    return `${trimmed} (browser preview mock — configuration looks valid)`;
  }

  private cloneSttTest(): SttTestSnapshot {
    return { ...this.sttTest };
  }

  private emitSttTestSnapshot(): SttTestSnapshot {
    const snapshot = this.cloneSttTest();
    for (const handler of this.sttTestHandlers) handler(snapshot);
    return snapshot;
  }

  /** Test helper: simulates a runtime STT test update (partial/final/error). */
  emitSttTest(patch: Partial<SttTestSnapshot>): SttTestSnapshot {
    this.sttTest = { ...this.sttTest, ...patch };
    return this.emitSttTestSnapshot();
  }

  async getSttTest(): Promise<SttTestSnapshot> {
    return this.cloneSttTest();
  }

  async startSttTest(): Promise<SttTestSnapshot> {
    await delay(10);
    if (!this.config.general.consent_given) {
      throw new Error("Consent is required before testing speech recognition.");
    }
    const engine = this.config.voice.engine;
    if (!(STT_ENGINES as readonly string[]).includes(engine)) {
      throw new Error(`Unknown speech recognition engine: ${engine}`);
    }
    this.sttTest = {
      active: true,
      state: "listening",
      engine,
      partial: "",
      final_text: "",
      detail: "",
      reason: "",
      elapsed_ms: 0,
      record_ms: 0,
      latency_ms: null,
      partials:
        this.config.voice.streaming_partials &&
        engine !== "cloud-http" &&
        engine !== "native-onnx",
    };
    return this.emitSttTestSnapshot();
  }

  async stopSttTest(): Promise<SttTestSnapshot> {
    if (!this.sttTest.active) return this.cloneSttTest();
    this.sttTest = {
      ...this.sttTest,
      active: false,
      state: "cancelled",
      reason: this.sttTest.partial ? "cancelled" : "before_speech",
      detail: "",
    };
    return this.emitSttTestSnapshot();
  }

  async listMicrophones(): Promise<string[]> {
    return ["Default microphone"];
  }

  async getAppInfo(): Promise<AppInfo> {
    return {
      version: APP_VERSION,
      config_path: "%APPDATA%\\Pilot\\config.json",
      data_dir: "%LOCALAPPDATA%\\Pilot",
      platform: "Web preview (mock backend)",
    };
  }

  async getKnowledge(): Promise<KnowledgeEntry[]> {
    return this.knowledge.map((entry) => ({ ...entry }));
  }

  async addKnowledgeEntry(topic: string, text: string): Promise<KnowledgeEntry[]> {
    const cleanText = text.trim();
    const cleanTopic = topic.trim();
    if (!cleanText) throw new Error("Knowledge text must not be empty.");
    const existing = this.knowledge.find(
      (entry) =>
        entry.topic.toLowerCase() === cleanTopic.toLowerCase() &&
        entry.text.toLowerCase() === cleanText.toLowerCase(),
    );
    if (!existing) {
      this.knowledge.push({
        id: this.nextKnowledgeId++,
        topic: cleanTopic,
        text: cleanText,
      });
      this.persist();
    }
    return this.getKnowledge();
  }

  async deleteKnowledgeEntry(id: number): Promise<KnowledgeEntry[]> {
    this.knowledge = this.knowledge.filter((entry) => entry.id !== id);
    this.persist();
    return this.getKnowledge();
  }

  async clearKnowledge(): Promise<KnowledgeEntry[]> {
    this.knowledge = [];
    this.persist();
    return [];
  }

  async openConfigFolder(): Promise<void> {
    /* no-op in the browser preview */
  }

  async openUrl(url: string): Promise<void> {
    if (!/^https?:\/\//i.test(url)) throw new Error("Only http(s) URLs can be opened.");
    /* no navigation in the browser preview — keeps tests and dev preview quiet */
  }

  async diagnostics(): Promise<string[]> {
    await delay(10);
    return [
      `Pilot ${APP_VERSION} — web preview (mock backend)`,
      `Config path: %APPDATA%\\Pilot\\config.json`,
      `Language: ${this.config.general.language} · Theme: ${this.config.appearance.theme} · Accent: ${this.config.appearance.accent}`,
      `Brain provider: ${this.config.brain.provider}`,
      `Speech recognition: ${this.config.voice.engine}`,
      `MCP server: ${this.config.mcp.enabled ? `enabled on 127.0.0.1:${this.config.mcp.port}` : "disabled"}`,
      `Windows automation: available only in the desktop app`,
      `Update repository: erikibolya/pilot`,
    ];
  }

  async getAuditLog(): Promise<string[]> {
    return [];
  }

  /** Test helper: seeds a fake recorded trace for the Debug & Logs page. */
  seedDebugTrace(info: DebugTraceInfo): void {
    this.debugTraces = [info, ...this.debugTraces.filter((trace) => trace.id !== info.id)];
  }

  async listDebugTraces(): Promise<DebugTraceInfo[]> {
    return this.debugTraces.map((trace) => ({
      ...trace,
      screenshots: [...trace.screenshots],
    }));
  }

  async getDebugReport(traceId: string | null, note: string): Promise<string> {
    const trace = traceId
      ? this.debugTraces.find((item) => item.id === traceId)
      : this.debugTraces[0];
    if (!trace) {
      throw new Error("No debug trace found.");
    }
    const lines = [
      "# Pilot debug report (browser preview mock)",
      `- Trace: ${trace.id}`,
      `- Instruction: ${trace.instruction}`,
      `- Outcome: ${trace.outcome}`,
      `- Events: ${trace.event_count}`,
    ];
    if (note.trim()) lines.push(`- User note (what went wrong): ${note.trim()}`);
    if (trace.screenshots.length > 0) {
      lines.push(`- Screenshots: ${trace.screenshots.join(", ")}`);
    }
    lines.push("", "## Full event timeline", "", "Mock trace events are only available in the desktop app.");
    return lines.join("\n");
  }

  async openDebugFolder(): Promise<string> {
    return "%APPDATA%\\Pilot\\traces";
  }

  async getOverlayEditor(): Promise<boolean> {
    return this.overlayEditor;
  }

  async startOverlayEditor(): Promise<void> {
    this.overlayEditor = true;
  }

  async stopOverlayEditor(): Promise<void> {
    this.overlayEditor = false;
  }

  async updateOverlayPreview(appearance: AppearanceConfig): Promise<void> {
    this.previewAppearance = structuredClone(appearance);
  }

  async onStatus(handler: (snapshot: StatusSnapshot) => void): Promise<UnlistenFn> {
    this.statusHandlers.add(handler);
    return () => {
      this.statusHandlers.delete(handler);
    };
  }

  async onToggleListening(handler: (payload: ToggleListeningPayload) => void): Promise<UnlistenFn> {
    this.toggleHandlers.add(handler);
    return () => {
      this.toggleHandlers.delete(handler);
    };
  }

  async onCheckUpdates(handler: () => void): Promise<UnlistenFn> {
    this.checkUpdatesHandlers.add(handler);
    return () => {
      this.checkUpdatesHandlers.delete(handler);
    };
  }

  async onSttTest(handler: (snapshot: SttTestSnapshot) => void): Promise<UnlistenFn> {
    this.sttTestHandlers.add(handler);
    return () => {
      this.sttTestHandlers.delete(handler);
    };
  }

  async onOverlayLayout(handler: (layout: OverlayLayoutConfig) => void): Promise<UnlistenFn> {
    this.overlayLayoutHandlers.add(handler);
    return () => {
      this.overlayLayoutHandlers.delete(handler);
    };
  }

  /** Test helper: simulates the tray "Check for Updates" menu item. */
  emitCheckUpdates(): void {
    for (const handler of this.checkUpdatesHandlers) handler();
  }

  /** Test helper: simulates the runtime overlay editor reporting a dragged layout. */
  emitOverlayLayout(layout: OverlayLayoutConfig): void {
    for (const handler of this.overlayLayoutHandlers) handler(layout);
  }
}

/* -------------------------------------------------------------------------- */
/* Singleton                                                                  */
/* -------------------------------------------------------------------------- */

export const mockBackend = new MockBackend();

let activeBackend: PilotBackend | null = null;

export function getBackend(): PilotBackend {
  if (!activeBackend) {
    activeBackend = isTauriRuntime() ? new TauriBackend() : mockBackend;
  }
  return activeBackend;
}

/** Test helper: force a specific backend (pass null to auto-detect again). */
export function setBackendForTests(backend: PilotBackend | null): void {
  activeBackend = backend;
}

/** Convenience: default proxy resolving the active backend lazily. */
export const backend: PilotBackend = {
  get kind() {
    return getBackend().kind;
  },
  getConfig: () => getBackend().getConfig(),
  saveConfig: (config) => getBackend().saveConfig(config),
  setSecret: (key, value) => getBackend().setSecret(key, value),
  secretExists: (key) => getBackend().secretExists(key),
  deleteSecret: (key) => getBackend().deleteSecret(key),
  checkUpdate: () => getBackend().checkUpdate(),
  installUpdate: () => getBackend().installUpdate(),
  getStatus: () => getBackend().getStatus(),
  setListening: (enabled) => getBackend().setListening(enabled),
  testBrain: (spec) => getBackend().testBrain(spec),
  getSttTest: () => getBackend().getSttTest(),
  startSttTest: () => getBackend().startSttTest(),
  stopSttTest: () => getBackend().stopSttTest(),
  listMicrophones: () => getBackend().listMicrophones(),
  getAppInfo: () => getBackend().getAppInfo(),
  getKnowledge: () => getBackend().getKnowledge(),
  addKnowledgeEntry: (topic, text) => getBackend().addKnowledgeEntry(topic, text),
  deleteKnowledgeEntry: (id) => getBackend().deleteKnowledgeEntry(id),
  clearKnowledge: () => getBackend().clearKnowledge(),
  openConfigFolder: () => getBackend().openConfigFolder(),
  openUrl: (url) => getBackend().openUrl(url),
  diagnostics: () => getBackend().diagnostics(),
  getAuditLog: () => getBackend().getAuditLog(),
  listDebugTraces: () => getBackend().listDebugTraces(),
  getDebugReport: (traceId, note) => getBackend().getDebugReport(traceId, note),
  openDebugFolder: () => getBackend().openDebugFolder(),
  getOverlayEditor: () => getBackend().getOverlayEditor(),
  startOverlayEditor: () => getBackend().startOverlayEditor(),
  stopOverlayEditor: () => getBackend().stopOverlayEditor(),
  updateOverlayPreview: (appearance) => getBackend().updateOverlayPreview(appearance),
  onStatus: (handler) => getBackend().onStatus(handler),
  onToggleListening: (handler) => getBackend().onToggleListening(handler),
  onCheckUpdates: (handler) => getBackend().onCheckUpdates(handler),
  onSttTest: (handler) => getBackend().onSttTest(handler),
  onOverlayLayout: (handler) => getBackend().onOverlayLayout(handler),
};

/** Error message extraction for rejected invoke()/mock calls. */
export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") return message;
  }
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

/** Copies text using the async Clipboard API with a legacy fallback. */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* fall through to the legacy path */
  }
  try {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "");
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    const ok = document.execCommand?.("copy") ?? false;
    document.body.removeChild(textarea);
    return ok;
  } catch {
    return false;
  }
}

export { README_URL, RELEASES_URL };
