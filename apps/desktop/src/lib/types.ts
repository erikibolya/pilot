/**
 * Typed contracts shared by the Pilot Settings frontend and the Tauri shell.
 *
 * Field names mirror `pilot_settings::PilotConfig` (serde snake_case) so the
 * same JSON shape travels over Tauri IPC and the browser-preview mock.
 */

export const APP_VERSION = "0.2.17";
export const RELEASES_URL = "https://github.com/erikibolya/pilot/releases";
export const README_URL = "https://github.com/erikibolya/pilot#readme";

export const LANGUAGES = ["en", "cs"] as const;
export type AppLanguage = (typeof LANGUAGES)[number];

export const MONITOR_MODES = ["active", "primary"] as const;
export type MonitorMode = (typeof MONITOR_MODES)[number];

export const STT_ENGINES = [
  "local-gpu",
  "local-cpu",
  "native-onnx",
  "cloud-http",
  "cloud-stream",
  "hybrid",
] as const;
export type SttEngineKind = (typeof STT_ENGINES)[number];

export const LOCAL_MODELS = ["small", "medium", "large-v3-turbo"] as const;
export type LocalModel = (typeof LOCAL_MODELS)[number];

export const LOCAL_DEVICES = ["auto", "cuda", "cpu"] as const;
export type LocalDevice = (typeof LOCAL_DEVICES)[number];

export const BRAIN_PROVIDERS = [
  "auto",
  "opencode",
  "openai-compatible",
  "ollama",
  "openrouter",
  "deepseek",
  "openai",
  "fake:demo",
] as const;
export type BrainProviderKind = (typeof BRAIN_PROVIDERS)[number];

export const THEMES = ["dark", "light", "system"] as const;
export type ThemePreference = (typeof THEMES)[number];

export const ACCENTS = ["amber", "indigo", "cyan", "violet"] as const;
export type AccentName = (typeof ACCENTS)[number];

export const CHIP_POSITIONS = ["bottom", "top"] as const;
export type ChipPosition = (typeof CHIP_POSITIONS)[number];

export const AUTONOMY_LEVELS = [0, 1, 2, 3, 4] as const;
export type AutonomyLevel = (typeof AUTONOMY_LEVELS)[number];

export interface GeneralConfig {
  language: AppLanguage;
  start_with_windows: boolean;
  close_to_tray: boolean;
  check_updates_on_start: boolean;
  onboarding_completed: boolean;
  consent_given: boolean;
  monitor_mode: MonitorMode;
}

export interface VoiceConfig {
  engine: SttEngineKind;
  language: string;
  local_model: LocalModel;
  local_device: LocalDevice;
  streaming_partials: boolean;
  hands_free: boolean;
  push_to_talk_key: string;
  vad_threshold: number;
  silence_ms: number;
  microphone_device: string;
  cloud_http_base_url: string;
  cloud_http_model: string;
  cloud_stream_provider: string;
  cloud_stream_model: string;
  hybrid_final_engine: SttEngineKind;
}

export interface BrainConfig {
  provider: string;
  opencode_url: string;
  opencode_password_file: string;
  language: string;
  vision: boolean;
  confirm_timeout_secs: number;
  fast_model: string;
  adaptive_effort: boolean;
  openai_compatible_base_url: string;
  ollama_url: string;
}

/** One per-app note (`pilot_settings::AppNote`). */
export interface AppNote {
  app: string;
  note: string;
}

export interface AutonomyConfig {
  level: AutonomyLevel;
  allow_passwords: boolean;
  allow_payments: boolean;
  allow_terminal: boolean;
  allow_send_without_confirm: boolean;
  per_app_notes: AppNote[];
}

/** Geometry, opacity and accent colour of one floating overlay element. */
export interface OverlayElementStyle {
  x: number;
  y: number;
  scale: number;
  opacity: number;
  color: string;
}

/** Accent colour and border thickness of the full-screen control frame. */
export interface ControlFrameStyle {
  color: string;
  thickness: number;
}

/** Per-element layout and styling of the on-screen overlays. */
export interface OverlayLayoutConfig {
  chip: OverlayElementStyle;
  answer: OverlayElementStyle;
  listening: OverlayElementStyle;
  confirm: OverlayElementStyle;
  control_frame: ControlFrameStyle;
}

export interface AppearanceConfig {
  theme: ThemePreference;
  accent: AccentName;
  chip_position: ChipPosition;
  listening_animation: boolean;
  control_frame: boolean;
  control_frame_opacity: number;
  /** 0 = keep the last Pilot answer on screen until replaced/hidden. */
  response_linger_secs: number;
  overlays: OverlayLayoutConfig;
}

export interface McpConfig {
  enabled: boolean;
  port: number;
  allow_drive: boolean;
  installed: string[];
}

/** One entry of the one-click MCP app-integration catalog. */
export interface McpCatalogEntry {
  id: string;
  name: string;
  target: string;
  description: string;
  kind: "local" | "remote" | string;
  command: string[];
  url: string | null;
  requires: string;
  warning: string;
  docs_url: string;
  category: string;
  installed: boolean;
  status: string;
  error: string | null;
}

export interface McpCatalogView {
  entries: McpCatalogEntry[];
  opencode_error: string | null;
}

export interface DebugConfig {
  /** Record verbose task traces (prompts, planner output, commands, results, screenshots). */
  enabled: boolean;
  /** Save captured screenshots in the trace folder while tracing. */
  save_screenshots: boolean;
  /** Number of most recent traces kept on disk (1..=100). */
  max_traces: number;
}

export interface PilotConfig {
  version: number;
  general: GeneralConfig;
  voice: VoiceConfig;
  brain: BrainConfig;
  autonomy: AutonomyConfig;
  appearance: AppearanceConfig;
  mcp: McpConfig;
  debug: DebugConfig;
}

/** Summary of one recorded debug trace (`pilot_desktop_lib::trace::DebugTraceInfo`). */
export interface DebugTraceInfo {
  id: string;
  created_at_ms: number;
  instruction: string;
  outcome: string;
  summary: string;
  event_count: number;
  screenshots: string[];
  dir: string;
}

export type PilotRuntimeStatus =
  | "idle"
  | "listening"
  | "transcribing"
  | "thinking"
  | "acting"
  | "error";

export interface StatusSnapshot {
  status: PilotRuntimeStatus;
  detail: string;
  provider: string;
  last_transcript: string;
  last_reply: string;
  updated_at: number;
}

export const STT_TEST_STATES = [
  "idle",
  "preparing",
  "listening",
  "transcribing",
  "done",
  "error",
  "cancelled",
] as const;
export type SttTestState = (typeof STT_TEST_STATES)[number];

/** Live state of the Settings → Voice speech-recognition test. */
export interface SttTestSnapshot {
  active: boolean;
  state: SttTestState;
  engine: string;
  partial: string;
  final_text: string;
  detail: string;
  reason: string;
  elapsed_ms: number;
  record_ms: number;
  latency_ms: number | null;
  partials: boolean;
}

export interface ReleaseInfo {
  version: string;
  tag: string;
  name: string;
  notes: string;
  html_url: string;
  installer_name?: string | null;
}

export interface UpdateCheckResult {
  status: "up_to_date" | "available" | "no_releases";
  current: string;
  latest?: string;
  release?: ReleaseInfo;
}

export interface AppInfo {
  version: string;
  config_path: string;
  data_dir: string;
  platform: string;
}

/** One structured durable knowledge item saved by Pilot or the user. */
export interface KnowledgeEntry {
  id: number;
  category: string;
  title: string;
  text: string;
  tags: string[];
}

/** Category name with the number of knowledge entries in it. */
export interface KnowledgeCategory {
  name: string;
  count: number;
}

/** Scheduled or recurring task managed by Pilot itself. */
export interface Automation {
  id: number;
  name: string;
  instruction: string;
  schedule_kind: "interval" | "daily" | "once" | string;
  interval_seconds: number;
  time_of_day: string;
  next_run_at: number;
  last_run_at: number | null;
  last_status: string;
  last_summary: string;
  enabled: boolean;
  created_at: number;
}

export interface NewAutomation {
  instruction: string;
  scheduleKind: "interval" | "daily" | "once";
  intervalMinutes?: number;
  timeOfDay?: string;
  runAt?: string;
}

/** Secret store keys used by the Settings UI. */
export const SECRET_KEYS = {
  sttCloudHttp: "stt_cloud_http_api_key",
  sttCloudStream: "stt_cloud_stream_api_key",
  brainOpenAi: "brain_openai_api_key",
  brainOpenRouter: "brain_openrouter_api_key",
  brainDeepSeek: "brain_deepseek_api_key",
  brainOpenAiCompatible: "brain_openai_compatible_api_key",
  mcpToken: "mcp_token",
} as const;

export type SecretKey = (typeof SECRET_KEYS)[keyof typeof SECRET_KEYS];

export function cloneConfig(config: PilotConfig): PilotConfig {
  return structuredClone(config);
}

export function isSttEngine(value: unknown): value is SttEngineKind {
  return typeof value === "string" && (STT_ENGINES as readonly string[]).includes(value);
}

export function isLanguage(value: unknown): value is AppLanguage {
  return typeof value === "string" && (LANGUAGES as readonly string[]).includes(value);
}

export function isValidSecretKey(key: string): boolean {
  return /^[a-z0-9_.-]{1,64}$/.test(key);
}
