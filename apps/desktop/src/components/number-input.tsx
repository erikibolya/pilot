import { useEffect, useState } from "react";
import { cn } from "../lib/cn";

export interface NumberInputProps {
  id?: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  onCommit: (value: number) => void;
  disabled?: boolean;
  invalid?: boolean;
  className?: string;
  "aria-describedby"?: string;
}

/**
 * Integer input that keeps a local draft while typing and only commits values
 * inside [min, max]. Out-of-range drafts are clamped on blur.
 */
export function NumberInput({
  id,
  value,
  min,
  max,
  step = 1,
  onCommit,
  disabled,
  invalid,
  className,
  ...aria
}: NumberInputProps) {
  const [draft, setDraft] = useState(String(value));

  useEffect(() => {
    setDraft(String(value));
  }, [value]);

  const commitIfValid = (raw: string) => {
    if (raw.trim() === "") return;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return;
    const rounded = Math.round(parsed);
    if (rounded >= min && rounded <= max && rounded !== value) onCommit(rounded);
  };

  return (
    <input
      id={id}
      type="number"
      inputMode="numeric"
      className={cn("pilot-input h-9 w-28 tabular-nums", className)}
      min={min}
      max={max}
      step={step}
      value={draft}
      disabled={disabled}
      aria-invalid={invalid ? "true" : undefined}
      onChange={(event) => {
        const raw = event.target.value;
        setDraft(raw);
        commitIfValid(raw);
      }}
      onBlur={() => {
        const parsed = Number(draft);
        if (draft.trim() === "" || !Number.isFinite(parsed)) {
          setDraft(String(value));
          return;
        }
        const clamped = Math.min(max, Math.max(min, Math.round(parsed)));
        setDraft(String(clamped));
        if (clamped !== value) onCommit(clamped);
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter") event.currentTarget.blur();
      }}
      {...aria}
    />
  );
}
