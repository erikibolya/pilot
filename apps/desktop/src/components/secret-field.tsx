import { useEffect, useId, useState } from "react";
import { Eye, EyeOff, KeyRound, ShieldCheck, Trash2, X } from "lucide-react";
import { backend, errorMessage } from "../lib/backend";
import { cn } from "../lib/cn";
import { useI18n } from "../i18n";
import { Badge, Button, Input } from "./ui";

export interface SecretFieldProps {
  secretKey: string;
  label: string;
  placeholder?: string;
  className?: string;
}

type Flash = "saved" | "removed" | null;

/**
 * Password-style secret editor backed by `set_secret` / `secret_exists` /
 * `delete_secret`. Secret values never travel through `save_config`.
 */
export function SecretField({ secretKey, label, placeholder, className }: SecretFieldProps) {
  const { t } = useI18n();
  const inputId = useId();
  const [configured, setConfigured] = useState<boolean | null>(null);
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [show, setShow] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [flash, setFlash] = useState<Flash>(null);

  useEffect(() => {
    let cancelled = false;
    setConfigured(null);
    setEditing(false);
    setValue("");
    setError(null);
    setFlash(null);
    backend
      .secretExists(secretKey)
      .then((exists) => {
        if (!cancelled) setConfigured(exists);
      })
      .catch(() => {
        if (!cancelled) setConfigured(false);
      });
    return () => {
      cancelled = true;
    };
  }, [secretKey]);

  const openEditor = () => {
    setEditing(true);
    setValue("");
    setShow(false);
    setError(null);
    setFlash(null);
  };

  const handleSave = async () => {
    const trimmed = value.trim();
    if (!trimmed) {
      setError(t("secrets.emptyError"));
      return;
    }
    setBusy(true);
    setError(null);
    setFlash(null);
    try {
      await backend.setSecret(secretKey, trimmed);
      setConfigured(true);
      setEditing(false);
      setValue("");
      setShow(false);
      setFlash("saved");
    } catch (err) {
      setError(`${t("secrets.saveError")} ${errorMessage(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async () => {
    setBusy(true);
    setError(null);
    setFlash(null);
    try {
      await backend.deleteSecret(secretKey);
      setConfigured(false);
      setEditing(false);
      setValue("");
      setFlash("removed");
    } catch (err) {
      setError(`${t("secrets.removeError")} ${errorMessage(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const isConfigured = configured === true;
  const showInput = editing || !isConfigured;

  return (
    <div className={cn("min-w-0", className)}>
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <label htmlFor={showInput ? inputId : undefined} className="text-[13px] font-medium text-secondary">
          {label}
        </label>
        {configured === null ? null : isConfigured ? (
          <Badge variant="success">
            <ShieldCheck className="size-3" aria-hidden="true" />
            {t("secrets.configured")}
          </Badge>
        ) : (
          <Badge variant="neutral">{t("secrets.notConfigured")}</Badge>
        )}
      </div>

      {showInput ? (
        <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
          <div className="relative min-w-0 flex-1">
            <KeyRound
              aria-hidden="true"
              className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted"
            />
            <Input
              id={inputId}
              type={show ? "text" : "password"}
              value={value}
              onChange={(event) => {
                setValue(event.target.value);
                if (error) setError(null);
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void handleSave();
                }
              }}
              placeholder={placeholder ?? t("secrets.placeholder")}
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
              className="pl-9 pr-10 font-mono text-[13px]"
            />
            <button
              type="button"
              onClick={() => setShow((current) => !current)}
              aria-label={show ? t("secrets.hide") : t("secrets.show")}
              aria-pressed={show}
              className="absolute right-2 top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded-md text-muted transition-colors hover:bg-hover hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
            >
              {show ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
            </button>
          </div>
          <div className="flex items-center gap-2">
            <Button variant="primary" size="sm" onClick={() => void handleSave()} disabled={busy}>
              {busy ? t("secrets.saving") : t("secrets.save")}
            </Button>
            {isConfigured ? (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setEditing(false);
                  setValue("");
                  setError(null);
                }}
                disabled={busy}
              >
                <X aria-hidden="true" />
                {t("secrets.cancel")}
              </Button>
            ) : null}
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <div className="flex h-9 min-w-0 flex-1 items-center gap-2 rounded-[10px] border border-line bg-input px-3 font-mono text-[13px] tracking-[0.2em] text-muted">
            <span aria-hidden="true">••••••••••••••••</span>
          </div>
          <Button variant="secondary" size="sm" onClick={openEditor} disabled={busy}>
            {t("secrets.replace")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            onClick={() => void handleRemove()}
            disabled={busy}
            className="text-danger hover:bg-danger-bg hover:text-danger"
          >
            <Trash2 aria-hidden="true" />
            {t("secrets.remove")}
          </Button>
        </div>
      )}

      <p className="mt-2 text-xs leading-relaxed text-muted">{t("secrets.storedNote")}</p>

      {flash ? (
        <p role="status" className="mt-1.5 text-xs font-medium text-success">
          {flash === "saved" ? t("secrets.saved") : t("secrets.removed")}
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="mt-1.5 break-words text-xs font-medium text-danger">
          {error}
        </p>
      ) : null}
    </div>
  );
}
