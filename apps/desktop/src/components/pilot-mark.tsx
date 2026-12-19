import { useId } from "react";
import { cn } from "../lib/cn";

/**
 * Pilot brand mark: a navigation arrow on an accent-gradient squircle.
 * Purely decorative — the product name is always rendered next to it.
 */
export function PilotMark({ className }: { className?: string }) {
  const rawId = useId();
  const gradientId = `pilot-mark-${rawId.replace(/[^a-zA-Z0-9_-]/g, "")}`;
  return (
    <svg
      viewBox="0 0 40 40"
      aria-hidden="true"
      className={cn("shrink-0 drop-shadow-[0_6px_14px_var(--pilot-accent-glow)]", className)}
    >
      <defs>
        <linearGradient id={gradientId} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor="var(--pilot-accent-hover)" />
          <stop offset="100%" stopColor="var(--pilot-accent)" />
        </linearGradient>
      </defs>
      <rect x="1" y="1" width="38" height="38" rx="11.5" fill={`url(#${gradientId})`} />
      <rect
        x="1.5"
        y="1.5"
        width="37"
        height="37"
        rx="11"
        fill="none"
        stroke="var(--pilot-on-accent)"
        strokeOpacity="0.18"
      />
      <path d="M20 8.2 30.8 30.8 20.7 25.4 9.2 30.8 20 8.2Z" fill="var(--pilot-on-accent)" />
      <path d="M20 8.2v17.2l10.8 5.4L20 8.2Z" fill="var(--pilot-on-accent)" fillOpacity="0.55" />
    </svg>
  );
}
