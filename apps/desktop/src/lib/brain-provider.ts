import { BRAIN_PROVIDERS, type BrainProviderKind } from "./types";

export interface ParsedBrainProvider {
  kind: BrainProviderKind;
  model: string;
}

export const DEFAULT_MODEL_BY_KIND: Partial<Record<BrainProviderKind, string>> = {
  opencode: "deepseek/deepseek-flash",
  "openai-compatible": "qwen2.5:7b",
  ollama: "qwen3:8b",
  openrouter: "anthropic/claude-sonnet-4",
  deepseek: "deepseek-chat",
  openai: "gpt-4o-mini",
};

/** Splits the stored `brain.provider` spec into the UI kind and model part. */
export function parseBrainProvider(spec: string): ParsedBrainProvider {
  const trimmed = spec.trim();
  if (trimmed === "fake:demo") return { kind: "fake:demo", model: "" };
  if (trimmed === "auto" || trimmed === "") return { kind: "auto", model: "" };
  const separator = trimmed.indexOf(":");
  if (separator === -1) return { kind: "auto", model: "" };
  const prefix = trimmed.slice(0, separator);
  const model = trimmed.slice(separator + 1).trim();
  if ((BRAIN_PROVIDERS as readonly string[]).includes(prefix) && prefix !== "fake:demo") {
    return { kind: prefix as BrainProviderKind, model };
  }
  return { kind: "auto", model: "" };
}

export function providerKindNeedsModel(
  kind: BrainProviderKind,
): kind is Exclude<BrainProviderKind, "auto" | "fake:demo"> {
  return kind !== "auto" && kind !== "fake:demo";
}

/** Builds the canonical provider spec stored in `brain.provider`. */
export function formatBrainProvider(kind: BrainProviderKind, model: string): string {
  if (kind === "auto" || kind === "fake:demo") return kind;
  const fallback = DEFAULT_MODEL_BY_KIND[kind] ?? "";
  const trimmed = model.trim();
  return `${kind}:${trimmed.length > 0 ? trimmed : fallback}`;
}

/** The resolved model text shown in the input (never empty for model providers). */
export function effectiveBrainModel(kind: BrainProviderKind, model: string): string {
  if (!providerKindNeedsModel(kind)) return "";
  const trimmed = model.trim();
  return trimmed.length > 0 ? trimmed : (DEFAULT_MODEL_BY_KIND[kind] ?? "");
}
