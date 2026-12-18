import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { copyText } from "../lib/backend";
import { Button, type ButtonSize, type ButtonVariant } from "./ui";

export interface CopyButtonProps {
  text: string;
  label: string;
  copiedLabel: string;
  variant?: ButtonVariant;
  size?: ButtonSize;
  className?: string;
  /** Render only the icon with an accessible label (for compact rows). */
  iconOnly?: boolean;
}

/** Clipboard button with a transient "Copied" confirmation. */
export function CopyButton({
  text,
  label,
  copiedLabel,
  variant = "secondary",
  size = "sm",
  className,
  iconOnly = false,
}: CopyButtonProps) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  const handleCopy = async () => {
    const ok = await copyText(text);
    if (timer.current) clearTimeout(timer.current);
    if (!ok) {
      setCopied(false);
      return;
    }
    setCopied(true);
    timer.current = setTimeout(() => setCopied(false), 1800);
  };

  return (
    <Button
      variant={variant}
      size={iconOnly ? "icon" : size}
      onClick={() => void handleCopy()}
      aria-label={copied ? copiedLabel : label}
      title={copied ? copiedLabel : label}
      data-copied={copied ? "true" : "false"}
      className={className}
    >
      {copied ? (
        <Check aria-hidden="true" className="text-success" />
      ) : (
        <Copy aria-hidden="true" />
      )}
      {iconOnly ? null : <span aria-hidden="true">{copied ? copiedLabel : label}</span>}
    </Button>
  );
}
