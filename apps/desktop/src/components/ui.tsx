import {
  useId,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
} from "react";
import { Check, ChevronDown, type LucideIcon } from "lucide-react";
import { cn } from "../lib/cn";

/* -------------------------------------------------------------------------- */
/* Button                                                                     */
/* -------------------------------------------------------------------------- */

export type ButtonVariant =
  | "primary"
  | "secondary"
  | "outline"
  | "ghost"
  | "danger"
  | "danger-soft"
  | "link";
export type ButtonSize = "xs" | "sm" | "md" | "lg" | "icon";

const buttonBase =
  "inline-flex shrink-0 select-none items-center justify-center gap-2 whitespace-nowrap font-medium transition-[background-color,border-color,color,box-shadow,opacity,transform] duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-canvas disabled:pointer-events-none disabled:opacity-50 active:scale-[0.985] [&_svg]:size-4 [&_svg]:shrink-0";

const buttonVariants: Record<ButtonVariant, string> = {
  primary:
    "bg-accent text-on-accent shadow-[0_10px_24px_-12px_var(--pilot-accent-glow)] hover:bg-accent-hover active:bg-accent-active",
  secondary:
    "border border-line-strong bg-raised text-primary hover:bg-hover active:bg-active",
  outline: "border border-line-strong bg-transparent text-primary hover:bg-hover active:bg-active",
  ghost: "bg-transparent text-secondary hover:bg-hover hover:text-primary",
  danger: "bg-danger text-inverse hover:opacity-90",
  "danger-soft": "border border-danger-border bg-danger-bg text-danger hover:bg-danger-bg/70",
  link: "px-0 text-accent underline-offset-4 hover:underline",
};

const buttonSizes: Record<ButtonSize, string> = {
  xs: "h-7 rounded-lg px-2.5 text-xs",
  sm: "h-8 rounded-lg px-3 text-[13px]",
  md: "h-9 rounded-[10px] px-3.5 text-sm",
  lg: "h-10 rounded-xl px-4 text-sm",
  icon: "h-8 w-8 rounded-lg",
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

export function Button({
  className,
  variant = "secondary",
  size = "md",
  type,
  ...props
}: ButtonProps) {
  return (
    <button
      type={type ?? "button"}
      className={cn(buttonBase, buttonVariants[variant], buttonSizes[size], className)}
      {...props}
    />
  );
}

/* -------------------------------------------------------------------------- */
/* Card                                                                       */
/* -------------------------------------------------------------------------- */

export interface CardProps {
  children: ReactNode;
  className?: string;
  "aria-label"?: string;
}

export function Card({ children, className, ...rest }: CardProps) {
  return (
    <section className={cn("pilot-card p-5 sm:p-6", className)} {...rest}>
      {children}
    </section>
  );
}

export interface SettingsCardProps {
  icon?: LucideIcon;
  title: string;
  description?: string;
  action?: ReactNode;
  children?: ReactNode;
  className?: string;
  tone?: "default" | "warning" | "danger";
}

export function SettingsCard({
  icon: Icon,
  title,
  description,
  action,
  children,
  className,
  tone = "default",
}: SettingsCardProps) {
  const headingId = useId();
  const iconTone =
    tone === "danger"
      ? "border-danger-border bg-danger-bg text-danger"
      : tone === "warning"
        ? "border-warning-border bg-warning-bg text-warning"
        : "border-accent-border bg-accent-soft text-accent";
  return (
    <Card className={className} aria-label={title}>
      <header className="flex items-start justify-between gap-4">
        <div className="flex min-w-0 items-start gap-3.5">
          {Icon ? (
            <span
              className={cn(
                "mt-0.5 grid h-9 w-9 shrink-0 place-items-center rounded-xl border",
                iconTone,
              )}
              aria-hidden="true"
            >
              <Icon className="size-[18px]" />
            </span>
          ) : null}
          <div className="min-w-0">
            <h2 id={headingId} className="text-[15px] font-semibold tracking-[-0.01em] text-primary">
              {title}
            </h2>
            {description ? (
              <p className="mt-1 max-w-[62ch] text-[13px] leading-relaxed text-muted">
                {description}
              </p>
            ) : null}
          </div>
        </div>
        {action ? <div className="flex shrink-0 items-center gap-2">{action}</div> : null}
      </header>
      {children ? <div className="mt-5">{children}</div> : null}
    </Card>
  );
}

/* -------------------------------------------------------------------------- */
/* Badge                                                                      */
/* -------------------------------------------------------------------------- */

export type BadgeVariant =
  | "accent"
  | "neutral"
  | "success"
  | "warning"
  | "danger"
  | "info"
  | "outline";

const badgeVariants: Record<BadgeVariant, string> = {
  accent: "border-accent-border bg-accent-soft text-accent",
  neutral: "border-line-strong bg-raised text-secondary",
  success: "border-success-border bg-success-bg text-success",
  warning: "border-warning-border bg-warning-bg text-warning",
  danger: "border-danger-border bg-danger-bg text-danger",
  info: "border-info-border bg-info-bg text-info",
  outline: "border-line-strong bg-transparent text-secondary",
};

export function Badge({
  variant = "neutral",
  className,
  children,
}: {
  variant?: BadgeVariant;
  className?: string;
  children: ReactNode;
}) {
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-full border px-2 py-0.5 text-[11px] font-semibold leading-none tracking-[0.01em]",
        badgeVariants[variant],
        className,
      )}
    >
      {children}
    </span>
  );
}

/* -------------------------------------------------------------------------- */
/* Switch                                                                     */
/* -------------------------------------------------------------------------- */

export interface SwitchProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  id?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  tone?: "accent" | "warning" | "danger";
  className?: string;
}

export function Switch({
  checked,
  onCheckedChange,
  disabled = false,
  id,
  tone = "accent",
  className,
  ...aria
}: SwitchProps) {
  const trackOn =
    tone === "danger"
      ? "bg-danger"
      : tone === "warning"
        ? "bg-warning"
        : "bg-accent";
  const knobOn = tone === "accent" ? "bg-on-accent" : "bg-inverse";
  return (
    <button
      type="button"
      role="switch"
      id={id}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        "relative inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full border border-transparent transition-colors duration-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface disabled:cursor-not-allowed disabled:opacity-45",
        checked ? trackOn : "bg-[var(--pilot-switch-off)]",
        className,
      )}
      {...aria}
    >
      <span
        aria-hidden="true"
        className={cn(
          "pointer-events-none block h-[18px] w-[18px] rounded-full shadow-[0_2px_5px_rgba(0,0,0,0.35)] transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]",
          checked ? cn("translate-x-[22px]", knobOn) : "translate-x-[2px] bg-[var(--pilot-knob)]",
        )}
      />
    </button>
  );
}

/* -------------------------------------------------------------------------- */
/* ToggleRow                                                                  */
/* -------------------------------------------------------------------------- */

export interface ToggleRowProps {
  title: string;
  description?: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  tone?: "accent" | "warning" | "danger";
  badge?: ReactNode;
  footnote?: ReactNode;
  className?: string;
}

export function ToggleRow({
  title,
  description,
  checked,
  onCheckedChange,
  disabled = false,
  tone = "accent",
  badge,
  footnote,
  className,
}: ToggleRowProps) {
  const baseId = useId();
  const titleId = `${baseId}-title`;
  const descId = `${baseId}-desc`;
  return (
    <div
      className={cn(
        "flex items-start justify-between gap-4 py-3.5 first:pt-0 last:pb-0",
        disabled && "opacity-80",
        className,
      )}
    >
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-2">
          <span id={titleId} className="text-sm font-medium text-primary">
            {title}
          </span>
          {badge}
        </div>
        {description ? (
          <p id={descId} className="mt-1 max-w-[58ch] text-[13px] leading-relaxed text-muted">
            {description}
          </p>
        ) : null}
        {footnote ? <div className="mt-1.5 text-xs leading-relaxed text-muted">{footnote}</div> : null}
      </div>
      <Switch
        checked={checked}
        onCheckedChange={onCheckedChange}
        disabled={disabled}
        tone={tone}
        aria-labelledby={titleId}
        aria-describedby={description ? descId : undefined}
        className="mt-0.5"
      />
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Field + Inputs                                                             */
/* -------------------------------------------------------------------------- */

export function Field({
  label,
  hint,
  htmlFor,
  children,
  className,
  action,
}: {
  label: string;
  hint?: ReactNode;
  htmlFor?: string;
  children: ReactNode;
  className?: string;
  action?: ReactNode;
}) {
  return (
    <div className={cn("min-w-0", className)}>
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <label htmlFor={htmlFor} className="text-[13px] font-medium text-secondary">
          {label}
        </label>
        {action}
      </div>
      {children}
      {hint ? <p className="mt-1.5 text-xs leading-relaxed text-muted">{hint}</p> : null}
    </div>
  );
}

export function Input({
  className,
  invalid,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & { invalid?: boolean }) {
  return (
    <input
      className={cn("pilot-input h-9", className)}
      aria-invalid={invalid ? "true" : undefined}
      {...props}
    />
  );
}

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export function Select({
  className,
  options,
  ...props
}: SelectHTMLAttributes<HTMLSelectElement> & { options: SelectOption[] }) {
  return (
    <div className={cn("relative", className)}>
      <select className="pilot-input h-9 cursor-pointer appearance-none pr-9" {...props}>
        {options.map((option) => (
          <option key={option.value} value={option.value} disabled={option.disabled}>
            {option.label}
          </option>
        ))}
      </select>
      <ChevronDown
        aria-hidden="true"
        className="pointer-events-none absolute right-3 top-1/2 size-4 -translate-y-1/2 text-muted"
      />
    </div>
  );
}

export interface SliderProps {
  value: number;
  min: number;
  max: number;
  step: number;
  onChange: (value: number) => void;
  disabled?: boolean;
  id?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-valuetext"?: string;
}

export function Slider({
  value,
  min,
  max,
  step,
  onChange,
  disabled,
  id,
  ...aria
}: SliderProps) {
  const clamped = Math.min(max, Math.max(min, value));
  const percent = max === min ? 0 : ((clamped - min) / (max - min)) * 100;
  const style = { "--pilot-range-fill": `${percent}%` } as CSSProperties;
  return (
    <input
      type="range"
      id={id}
      className="pilot-range"
      min={min}
      max={max}
      step={step}
      value={clamped}
      disabled={disabled}
      style={style}
      onChange={(event) => onChange(Number(event.target.value))}
      {...aria}
    />
  );
}

/* -------------------------------------------------------------------------- */
/* Segmented control (single select, accessible radio group)                  */
/* -------------------------------------------------------------------------- */

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  icon?: LucideIcon;
}

export function Segmented<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  className,
  size = "md",
}: {
  options: SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel: string;
  className?: string;
  size?: "sm" | "md";
}) {
  return (
    <div
      role="radiogroup"
      aria-label={ariaLabel}
      className={cn(
        "inline-flex flex-wrap items-center gap-1 rounded-xl border border-line bg-input p-1",
        className,
      )}
    >
      {options.map((option) => {
        const active = option.value === value;
        const Icon = option.icon;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={active}
            onClick={() => onChange(option.value)}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-lg font-medium transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus",
              size === "sm" ? "h-7 px-2.5 text-xs" : "h-8 px-3 text-[13px]",
              active
                ? "bg-accent-soft text-accent shadow-[inset_0_0_0_1px_var(--pilot-accent-border)]"
                : "text-muted hover:bg-hover hover:text-primary",
            )}
          >
            {Icon ? <Icon className="size-3.5" aria-hidden="true" /> : null}
            {option.label}
          </button>
        );
      })}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Notice banner                                                              */
/* -------------------------------------------------------------------------- */

export type NoticeTone = "info" | "success" | "warning" | "danger" | "neutral";

const noticeTones: Record<NoticeTone, string> = {
  info: "border-info-border bg-info-bg text-info",
  success: "border-success-border bg-success-bg text-success",
  warning: "border-warning-border bg-warning-bg text-warning",
  danger: "border-danger-border bg-danger-bg text-danger",
  neutral: "border-line-strong bg-raised text-secondary",
};

export function Notice({
  tone = "info",
  icon: Icon,
  title,
  children,
  action,
  className,
}: {
  tone?: NoticeTone;
  icon?: LucideIcon;
  title?: string;
  children?: ReactNode;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div
      role={tone === "danger" ? "alert" : "status"}
      className={cn(
        "flex items-start gap-3 rounded-xl border px-4 py-3 text-[13px] leading-relaxed",
        noticeTones[tone],
        className,
      )}
    >
      {Icon ? <Icon className="mt-0.5 size-4 shrink-0" aria-hidden="true" /> : null}
      <div className="min-w-0 flex-1">
        {title ? <p className="font-semibold">{title}</p> : null}
        {children ? (
          <div className={cn("break-words", title && "mt-0.5", "opacity-90")}>{children}</div>
        ) : null}
      </div>
      {action ? <div className="shrink-0">{action}</div> : null}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Key-value row (About)                                                      */
/* -------------------------------------------------------------------------- */

export function InfoRow({
  label,
  children,
  mono = false,
}: {
  label: string;
  children: ReactNode;
  mono?: boolean;
}) {
  return (
    <div className="flex flex-col gap-1 py-3 first:pt-0 last:pb-0 sm:flex-row sm:items-baseline sm:gap-6">
      <dt className="w-44 shrink-0 text-[13px] text-muted">{label}</dt>
      <dd
        className={cn(
          "min-w-0 flex-1 break-all text-[13px] text-primary",
          mono && "font-mono text-[12.5px] leading-relaxed",
        )}
      >
        {children}
      </dd>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Divider                                                                    */
/* -------------------------------------------------------------------------- */

export function Divider({ className }: { className?: string }) {
  return <hr className={cn("my-4 border-0 border-t border-line", className)} />;
}

/* -------------------------------------------------------------------------- */
/* Check mark used by selectable cards                                        */
/* -------------------------------------------------------------------------- */

export function SelectedMark({ selected }: { selected: boolean }) {
  if (!selected) return null;
  return (
    <span
      aria-hidden="true"
      className="grid size-5 shrink-0 place-items-center rounded-full bg-accent text-on-accent"
    >
      <Check className="size-3" strokeWidth={3} />
    </span>
  );
}
