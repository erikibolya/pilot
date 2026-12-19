import {
  BookOpen,
  BrainCircuit,
  Bug,
  CalendarClock,
  Info,
  Mic,
  Palette,
  Pause,
  Play,
  Plug,
  Settings,
  ShieldCheck,
  type LucideIcon,
} from "lucide-react";
import { useI18n, type TranslationKey } from "../i18n";
import { cn } from "../lib/cn";
import type { PilotRuntimeStatus, StatusSnapshot } from "../lib/types";
import { PilotMark } from "./pilot-mark";
import { Badge, Button } from "./ui";

export type SectionId =
  | "general"
  | "voice"
  | "brain"
  | "memory"
  | "automations"
  | "mcp"
  | "autonomy"
  | "appearance"
  | "debug"
  | "about";

export const SECTION_IDS: SectionId[] = [
  "general",
  "voice",
  "brain",
  "memory",
  "automations",
  "mcp",
  "autonomy",
  "appearance",
  "debug",
  "about",
];

interface NavItem {
  id: SectionId;
  icon: LucideIcon;
  labelKey: TranslationKey;
}

const NAV_GROUPS: { labelKey: TranslationKey; items: NavItem[] }[] = [
  {
    labelKey: "nav.preferences",
    items: [
      { id: "general", icon: Settings, labelKey: "nav.general" },
      { id: "voice", icon: Mic, labelKey: "nav.voice" },
      { id: "brain", icon: BrainCircuit, labelKey: "nav.brain" },
      { id: "memory", icon: BookOpen, labelKey: "nav.memory" },
      { id: "automations", icon: CalendarClock, labelKey: "nav.automations" },
      { id: "mcp", icon: Plug, labelKey: "nav.mcp" },
    ],
  },
  {
    labelKey: "nav.system",
    items: [
      { id: "autonomy", icon: ShieldCheck, labelKey: "nav.autonomy" },
      { id: "appearance", icon: Palette, labelKey: "nav.appearance" },
      { id: "debug", icon: Bug, labelKey: "nav.debug" },
      { id: "about", icon: Info, labelKey: "nav.about" },
    ],
  },
];

const STATUS_LABEL_KEYS: Record<PilotRuntimeStatus, TranslationKey> = {
  idle: "status.idle",
  listening: "status.listening",
  transcribing: "status.transcribing",
  thinking: "status.thinking",
  acting: "status.acting",
  error: "status.error",
};

function statusDotClass(status: PilotRuntimeStatus): string {
  switch (status) {
    case "listening":
      return "bg-accent pilot-anim-dot shadow-[0_0_10px_var(--pilot-accent-glow)]";
    case "transcribing":
      return "bg-info pilot-anim-dot";
    case "thinking":
      return "bg-accent pilot-anim-dot shadow-[0_0_10px_var(--pilot-accent-glow)]";
    case "acting":
      return "bg-warning pilot-anim-dot shadow-[0_0_10px_var(--pilot-warning)]";
    case "error":
      return "bg-danger";
    default:
      return "bg-muted";
  }
}

function isRuntimeStatus(value: unknown): value is PilotRuntimeStatus {
  return typeof value === "string" && value in STATUS_LABEL_KEYS;
}

export interface SidebarProps {
  section: SectionId;
  onNavigate: (section: SectionId) => void;
  status: StatusSnapshot | null;
  version: string;
  listeningBusy: boolean;
  listeningError: string | null;
  onToggleListening: () => void;
}

export function Sidebar({
  section,
  onNavigate,
  status,
  version,
  listeningBusy,
  listeningError,
  onToggleListening,
}: SidebarProps) {
  const { t } = useI18n();
  const runtimeStatus: PilotRuntimeStatus =
    status && isRuntimeStatus(status.status) ? status.status : "idle";
  const listening = runtimeStatus === "listening";
  const statusLabel = t(STATUS_LABEL_KEYS[runtimeStatus]);

  return (
    <aside className="pilot-sidebar-glow flex h-full w-[232px] shrink-0 flex-col border-r border-line bg-sidebar">
      {/* Brand */}
      <div className="flex items-center gap-3 px-4 pb-4 pt-5">
        <PilotMark className="size-9" />
        <div className="flex min-w-0 items-center gap-2">
          <span className="text-[17px] font-semibold tracking-[-0.02em] text-primary">
            {t("app.name")}
          </span>
          <Badge variant="accent" className="px-1.5 text-[10px] tracking-[0.06em]">
            {t("app.beta")}
          </Badge>
        </div>
      </div>

      {/* Navigation */}
      <div className="pilot-scroll flex-1 px-3 pb-3">
        <nav aria-label={t("app.settings")} className="space-y-6">
          {NAV_GROUPS.map((group) => (
            <div key={group.labelKey}>
              <p className="mb-1.5 px-2.5 text-[11px] font-semibold uppercase tracking-[0.1em] text-faint">
                {t(group.labelKey)}
              </p>
              <ul className="space-y-0.5">
                {group.items.map((item) => {
                  const active = section === item.id;
                  const Icon = item.icon;
                  return (
                    <li key={item.id}>
                      <button
                        type="button"
                        aria-current={active ? "page" : undefined}
                        onClick={() => onNavigate(item.id)}
                        className={cn(
                          "flex h-9 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-[13px] font-medium transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
                          active
                            ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                            : "text-secondary hover:bg-hover hover:text-primary",
                        )}
                      >
                        <Icon
                          aria-hidden="true"
                          className={cn(
                            "size-4 shrink-0 transition-colors",
                            active ? "text-accent" : "text-muted",
                          )}
                        />
                        <span className="truncate">{t(item.labelKey)}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </nav>
      </div>

      {/* Live status + listening toggle */}
      <div className="space-y-2.5 border-t border-line px-3 pb-3.5 pt-3">
        <div
          data-testid="status-pill"
          data-status={runtimeStatus}
          className="rounded-xl border border-line bg-surface/70 px-3 py-2.5"
        >
          <div className="flex items-center gap-2">
            <span
              aria-hidden="true"
              className={cn("size-2 shrink-0 rounded-full", statusDotClass(runtimeStatus))}
            />
            <span className="text-[13px] font-semibold text-primary">{statusLabel}</span>
          </div>
          <p className="mt-1 truncate text-[11px] leading-relaxed text-muted" title={status?.detail}>
            {status?.detail || (listening ? t("status.liveHint") : t("status.pausedHint"))}
          </p>
        </div>

        <Button
          variant={listening ? "secondary" : "primary"}
          size="sm"
          className="w-full justify-center"
          onClick={onToggleListening}
          disabled={listeningBusy}
          data-listening={listening ? "true" : "false"}
        >
          {listening ? (
            <Pause aria-hidden="true" />
          ) : (
            <Play aria-hidden="true" />
          )}
          {listening ? t("status.pauseListening") : t("status.resumeListening")}
        </Button>
        {listeningError ? (
          <p role="alert" className="text-[11px] leading-relaxed text-danger">
            {t("status.toggleError")}
          </p>
        ) : null}

        <div className="flex items-center justify-between px-0.5 pt-1 text-[11px] text-faint">
          <span className="font-mono">v{version}</span>
          <span className="inline-flex items-center gap-1">
            <Mic aria-hidden="true" className="size-3" />
            {t("app.name")}
          </span>
        </div>
      </div>
    </aside>
  );
}
