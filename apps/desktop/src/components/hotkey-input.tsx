import { useRef, useState, type KeyboardEvent } from "react";
import { Keyboard, X } from "lucide-react";
import { cn } from "../lib/cn";

const PURE_MODIFIERS = new Set(["Control", "Alt", "Shift", "Meta", "OS", "AltGraph", "CapsLock"]);

export interface HotkeyInputProps {
  id?: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  capturingLabel: string;
  clearLabel: string;
  describedBy?: string;
}

/**
 * Shortcut capture field. Focus it and press the desired key combination
 * (e.g. F9 or Ctrl+Space); it stores a normalized lowercase string.
 */
export function HotkeyInput({
  id,
  value,
  onChange,
  placeholder,
  capturingLabel,
  clearLabel,
  describedBy,
}: HotkeyInputProps) {
  const [capturing, setCapturing] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Tab") return;
    if (event.key === "Escape") {
      setCapturing(false);
      event.currentTarget.blur();
      return;
    }
    if (PURE_MODIFIERS.has(event.key)) {
      event.preventDefault();
      return;
    }
    event.preventDefault();
    const parts: string[] = [];
    if (event.ctrlKey) parts.push("ctrl");
    if (event.altKey) parts.push("alt");
    if (event.shiftKey) parts.push("shift");
    if (event.metaKey) parts.push("win");
    let key = event.key;
    if (key === " ") key = "space";
    if (key === "Escape") key = "esc";
    parts.push(key.toLowerCase());
    onChange(parts.join("+"));
    setCapturing(false);
    event.currentTarget.blur();
  };

  return (
    <div className="relative w-full max-w-xs">
      <Keyboard
        aria-hidden="true"
        className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted"
      />
      <input
        ref={inputRef}
        id={id}
        type="text"
        readOnly
        value={capturing ? "" : value}
        placeholder={capturing ? capturingLabel : placeholder}
        onFocus={() => setCapturing(true)}
        onBlur={() => setCapturing(false)}
        onKeyDown={handleKeyDown}
        aria-describedby={describedBy}
        spellCheck={false}
        autoComplete="off"
        className={cn(
          "pilot-input h-9 cursor-pointer pl-9 pr-9 font-mono text-[13px] lowercase",
          capturing && "border-accent shadow-[0_0_0_3px_rgb(var(--pilot-accent-rgb)/0.18)]",
        )}
      />
      {value && !capturing ? (
        <button
          type="button"
          aria-label={clearLabel}
          title={clearLabel}
          onClick={() => {
            onChange("");
            inputRef.current?.focus();
          }}
          className="absolute right-2 top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded-md text-muted transition-colors hover:bg-hover hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          <X className="size-3.5" aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}
