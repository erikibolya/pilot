import {
  ACCENTS,
  AUTONOMY_LEVELS,
  CHIP_POSITIONS,
  LANGUAGES,
  LOCAL_DEVICES,
  LOCAL_MODELS,
  MONITOR_MODES,
  STT_ENGINES,
  THEMES,
  type AccentName,
  type AppLanguage,
  type AppNote,
  type AutonomyLevel,
  type BrainConfig,
  type ChipPosition,
  type ControlFrameStyle,
  type LocalDevice,
  type LocalModel,
  type MonitorMode,
  type OverlayElementStyle,
  type OverlayLayoutConfig,
  type PilotConfig,
  type SttEngineKind,
  type SttTestSnapshot,
  type ThemePreference,
} from "./types";

/** Mirror of `pilot_settings::OverlayLayoutConfig::default()`. */
export function createDefaultOverlayLayout(): OverlayLayoutConfig {
  return {
    chip: { x: 0.5, y: 0.7, scale: 1, opacity: 1, color: "" },
    answer: { x: 0.5, y: 0.36, scale: 1, opacity: 1, color: "" },
    listening: { x: 0.5, y: 0.896, scale: 1, opacity: 1, color: "" },
    confirm: { x: 0.88, y: 0.88, scale: 1, opacity: 1, color: "" },
    control_frame: { color: "", thickness: 1 },
  };
}

/** Idle snapshot matching `pilot_desktop_lib::state::SttTestSnapshot::default()`. */
export function createIdleSttTest(): SttTestSnapshot {
  return {
    active: false,
    state: "idle",
    engine: "",
    partial: "",
    final_text: "",
    detail: "",
    reason: "",
    elapsed_ms: 0,
    record_ms: 0,
    latency_ms: null,
    partials: false,
  };
}

/**
 * Mirror of `pilot_settings::default_config()` (crates/pilot-settings).
 * Keep in sync when the Rust defaults change.
 */
export function createDefaultConfig(): PilotConfig {
  return {
    version: 1,
    general: {
      language: "en",
      start_with_windows: false,
      close_to_tray: true,
      check_updates_on_start: true,
      onboarding_completed: false,
      consent_given: false,
      monitor_mode: "active",
    },
    voice: {
      engine: "local-gpu",
      language: "cs",
      local_model: "small",
      local_device: "auto",
      streaming_partials: true,
      hands_free: true,
      push_to_talk_key: "f9",
      vad_threshold: 0.012,
      silence_ms: 900,
      microphone_device: "",
      cloud_http_base_url: "",
      cloud_http_model: "whisper-large-v3-turbo",
      cloud_stream_provider: "deepgram",
      cloud_stream_model: "",
      hybrid_final_engine: "cloud-http",
    },
    brain: {
      provider: "auto",
      opencode_url: "http://127.0.0.1:28894",
      opencode_password_file: "%USERPROFILE%\\.config\\opencode\\service.json",
      language: "cs",
      vision: true,
      confirm_timeout_secs: 30,
      fast_model: "",
      adaptive_effort: true,
      openai_compatible_base_url: "",
      ollama_url: "",
    },
    autonomy: {
      level: 2,
      allow_passwords: false,
      allow_payments: false,
      allow_terminal: false,
      allow_send_without_confirm: false,
      per_app_notes: [],
    },
    appearance: {
      theme: "dark",
      accent: "amber",
      chip_position: "bottom",
      listening_animation: true,
      control_frame: true,
      control_frame_opacity: 0.85,
      response_linger_secs: 0,
      overlays: createDefaultOverlayLayout(),
    },
    mcp: {
      enabled: true,
      port: 8766,
      allow_drive: false,
      installed: [],
    },
    debug: {
      enabled: false,
      save_screenshots: true,
      max_traces: 20,
    },
  };
}

export function createDefaultBrainConfig(): BrainConfig {
  return createDefaultConfig().brain;
}

type Loose = Record<string, unknown>;

function asRecord(value: unknown): Loose {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Loose)
    : {};
}

function bool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function num(value: unknown, fallback: number, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
}

function str(value: unknown, fallback: string): string {
  return typeof value === "string" ? value : fallback;
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
  return typeof value === "string" && (allowed as readonly string[]).includes(value)
    ? (value as T)
    : fallback;
}

const OVERLAY_HEX_COLOR = /^#[0-9a-f]{6}$/i;

/** Empty (theme default) or lowercase `#rrggbb`; anything else resets to "". */
function normalizeOverlayColor(value: unknown): string {
  if (typeof value !== "string") return "";
  const trimmed = value.trim();
  return OVERLAY_HEX_COLOR.test(trimmed) ? trimmed.toLowerCase() : "";
}

function normalizeOverlayElement(
  value: unknown,
  fallback: OverlayElementStyle,
): OverlayElementStyle {
  const record = asRecord(value);
  return {
    x: num(record.x, fallback.x, 0, 1),
    y: num(record.y, fallback.y, 0, 1),
    scale: num(record.scale, fallback.scale, 0.6, 1.6),
    opacity: num(record.opacity, fallback.opacity, 0.35, 1),
    color: normalizeOverlayColor(record.color),
  };
}

function normalizeControlFrame(value: unknown, fallback: ControlFrameStyle): ControlFrameStyle {
  const record = asRecord(value);
  return {
    color: normalizeOverlayColor(record.color),
    thickness: num(record.thickness, fallback.thickness, 0.5, 2),
  };
}

function clampLanguage(value: unknown, fallback: AppLanguage): AppLanguage {
  return oneOf<AppLanguage>(value, LANGUAGES, fallback);
}

function normalizePerAppNotes(value: unknown): AppNote[] {
  const out: AppNote[] = [];
  const push = (app: unknown, note: unknown) => {
    if (typeof app === "string" && typeof note === "string") {
      const trimmedApp = app.trim();
      if (trimmedApp.length > 0) out.push({ app: trimmedApp, note: note.trim() });
    }
  };
  if (Array.isArray(value)) {
    for (const entry of value) {
      const record = asRecord(entry);
      push(record.app, record.note);
    }
  } else {
    // Tolerate an older map-shaped draft.
    for (const [app, note] of Object.entries(asRecord(value))) push(app, note);
  }
  return out;
}

/**
 * Defensive normalisation when config arrives from an older file, a partially
 * written backend, or an in-browser mock. Keeps every field inside its valid
 * range so the UI never renders invalid controls.
 */
export function normalizeConfig(raw: unknown): PilotConfig {
  const defaults = createDefaultConfig();
  const root = asRecord(raw);
  const general = asRecord(root.general);
  const voice = asRecord(root.voice);
  const brain = asRecord(root.brain);
  const autonomy = asRecord(root.autonomy);
  const appearance = asRecord(root.appearance);
  const overlays = asRecord(appearance.overlays);
  const mcp = asRecord(root.mcp);
  const debug = asRecord(root.debug);

  const rawLevel = autonomy.level;
  const level: AutonomyLevel =
    typeof rawLevel === "number" && (AUTONOMY_LEVELS as readonly number[]).includes(rawLevel)
      ? (rawLevel as AutonomyLevel)
      : defaults.autonomy.level;

  return {
    version: typeof root.version === "number" ? root.version : defaults.version,
    general: {
      language: clampLanguage(general.language, defaults.general.language),
      start_with_windows: bool(general.start_with_windows, defaults.general.start_with_windows),
      close_to_tray: bool(general.close_to_tray, defaults.general.close_to_tray),
      check_updates_on_start: bool(
        general.check_updates_on_start,
        defaults.general.check_updates_on_start,
      ),
      onboarding_completed: bool(
        general.onboarding_completed,
        defaults.general.onboarding_completed,
      ),
      consent_given: bool(general.consent_given, defaults.general.consent_given),
      monitor_mode: oneOf<MonitorMode>(
        general.monitor_mode,
        MONITOR_MODES,
        defaults.general.monitor_mode,
      ),
    },
    voice: {
      engine: oneOf<SttEngineKind>(voice.engine, STT_ENGINES, defaults.voice.engine),
      language: str(voice.language, defaults.voice.language),
      local_model: oneOf<LocalModel>(voice.local_model, LOCAL_MODELS, defaults.voice.local_model),
      local_device: oneOf<LocalDevice>(
        voice.local_device,
        LOCAL_DEVICES,
        defaults.voice.local_device,
      ),
      streaming_partials: bool(voice.streaming_partials, defaults.voice.streaming_partials),
      hands_free: bool(voice.hands_free, defaults.voice.hands_free),
      push_to_talk_key: str(voice.push_to_talk_key, defaults.voice.push_to_talk_key),
      vad_threshold: num(voice.vad_threshold, defaults.voice.vad_threshold, 0.001, 0.2),
      silence_ms: Math.round(num(voice.silence_ms, defaults.voice.silence_ms, 200, 5000)),
      microphone_device: str(voice.microphone_device, defaults.voice.microphone_device),
      cloud_http_base_url: str(voice.cloud_http_base_url, defaults.voice.cloud_http_base_url),
      cloud_http_model: str(voice.cloud_http_model, defaults.voice.cloud_http_model),
      cloud_stream_provider: str(voice.cloud_stream_provider, defaults.voice.cloud_stream_provider),
      cloud_stream_model: str(voice.cloud_stream_model, defaults.voice.cloud_stream_model),
      hybrid_final_engine: oneOf<SttEngineKind>(
        voice.hybrid_final_engine,
        STT_ENGINES,
        defaults.voice.hybrid_final_engine,
      ),
    },
    brain: {
      provider: str(brain.provider, defaults.brain.provider),
      opencode_url: str(brain.opencode_url, defaults.brain.opencode_url),
      opencode_password_file: str(
        brain.opencode_password_file,
        defaults.brain.opencode_password_file,
      ),
      language: str(brain.language, defaults.brain.language),
      vision: bool(brain.vision, defaults.brain.vision),
      confirm_timeout_secs: Math.round(
        num(brain.confirm_timeout_secs, defaults.brain.confirm_timeout_secs, 5, 300),
      ),
      fast_model: str(brain.fast_model, defaults.brain.fast_model),
      adaptive_effort: bool(brain.adaptive_effort, defaults.brain.adaptive_effort),
      openai_compatible_base_url: str(
        brain.openai_compatible_base_url,
        defaults.brain.openai_compatible_base_url,
      ),
      ollama_url: str(brain.ollama_url, defaults.brain.ollama_url),
    },
    autonomy: {
      level,
      allow_passwords: bool(autonomy.allow_passwords, defaults.autonomy.allow_passwords),
      allow_payments: bool(autonomy.allow_payments, defaults.autonomy.allow_payments),
      allow_terminal: bool(autonomy.allow_terminal, defaults.autonomy.allow_terminal),
      allow_send_without_confirm: bool(
        autonomy.allow_send_without_confirm,
        defaults.autonomy.allow_send_without_confirm,
      ),
      per_app_notes: normalizePerAppNotes(autonomy.per_app_notes),
    },
    appearance: {
      theme: oneOf<ThemePreference>(appearance.theme, THEMES, defaults.appearance.theme),
      accent: oneOf<AccentName>(appearance.accent, ACCENTS, defaults.appearance.accent),
      chip_position: oneOf<ChipPosition>(
        appearance.chip_position,
        CHIP_POSITIONS,
        defaults.appearance.chip_position,
      ),
      listening_animation: bool(
        appearance.listening_animation,
        defaults.appearance.listening_animation,
      ),
      control_frame: bool(appearance.control_frame, defaults.appearance.control_frame),
      control_frame_opacity: num(
        appearance.control_frame_opacity,
        defaults.appearance.control_frame_opacity,
        0,
        1,
      ),
      response_linger_secs: Math.round(
        num(
          appearance.response_linger_secs,
          defaults.appearance.response_linger_secs,
          0,
          3600,
        ),
      ),
      overlays: {
        chip: normalizeOverlayElement(overlays.chip, defaults.appearance.overlays.chip),
        answer: normalizeOverlayElement(overlays.answer, defaults.appearance.overlays.answer),
        listening: normalizeOverlayElement(
          overlays.listening,
          defaults.appearance.overlays.listening,
        ),
        confirm: normalizeOverlayElement(overlays.confirm, defaults.appearance.overlays.confirm),
        control_frame: normalizeControlFrame(
          overlays.control_frame,
          defaults.appearance.overlays.control_frame,
        ),
      },
    },
    mcp: {
      enabled: bool(mcp.enabled, defaults.mcp.enabled),
      port: Math.round(num(mcp.port, defaults.mcp.port, 1024, 65535)),
      allow_drive: bool(mcp.allow_drive, defaults.mcp.allow_drive),
      installed: Array.isArray(mcp.installed)
        ? mcp.installed
            .filter((id): id is string => typeof id === "string")
            .map((id) => id.trim().toLowerCase())
            .filter((id) => /^[a-z0-9_-]{1,48}$/.test(id))
            .filter((id, index, all) => all.indexOf(id) === index)
        : [...defaults.mcp.installed],
    },
    debug: {
      enabled: bool(debug.enabled, defaults.debug.enabled),
      save_screenshots: bool(debug.save_screenshots, defaults.debug.save_screenshots),
      max_traces: Math.round(num(debug.max_traces, defaults.debug.max_traces, 1, 100)),
    },
  };
}
