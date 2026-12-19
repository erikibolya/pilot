import { describe, expect, it } from "vitest";
import { translate } from "../src/i18n";
import { cs } from "../src/i18n/cs";
import { en } from "../src/i18n/en";
import {
  effectiveBrainModel,
  formatBrainProvider,
  parseBrainProvider,
  providerKindNeedsModel,
} from "../src/lib/brain-provider";
import { createDefaultConfig, normalizeConfig } from "../src/lib/defaults";

function flatten(value: unknown, prefix = ""): [string, string][] {
  const out: [string, string][] = [];
  if (typeof value === "string") {
    out.push([prefix, value]);
  } else if (value && typeof value === "object") {
    for (const [key, child] of Object.entries(value)) {
      out.push(...flatten(child, prefix ? `${prefix}.${key}` : key));
    }
  }
  return out;
}

describe("i18n dictionaries", () => {
  it("Czech mirrors every key in English with a non-empty translation", () => {
    const enEntries = flatten(en);
    const csMap = new Map(flatten(cs));
    expect(csMap.size).toBe(enEntries.length);
    for (const [key, value] of enEntries) {
      expect(value.trim().length, `empty en value: ${key}`).toBeGreaterThan(0);
      expect(csMap.has(key), `missing cs key: ${key}`).toBe(true);
      expect(csMap.get(key)?.trim().length, `empty cs value: ${key}`).toBeGreaterThan(0);
    }
  });

  it("interpolates parameters in both languages", () => {
    expect(translate("en", "updates.available.title", { version: "0.3.0" })).toBe(
      "Update available: Pilot 0.3.0",
    );
    expect(translate("cs", "updates.available.title", { version: "0.3.0" })).toBe(
      "Dostupná aktualizace: Pilot 0.3.0",
    );
    expect(translate("en", "voice.silence.value", { value: 800 })).toBe("800 ms");
    expect(translate("cs", "voice.silence.value", { value: 800 })).toBe("800 ms");
  });

  it("falls back to English for unknown languages", () => {
    expect(translate("en", "nav.general")).toBe("General");
    expect(translate("cs", "nav.general")).toBe("Obecné");
  });
});

describe("config defaults and normalisation", () => {
  it("creates the documented defaults", () => {
    const config = createDefaultConfig();
    expect(config.version).toBe(1);
    expect(config.general.language).toBe("en");
    expect(config.general.onboarding_completed).toBe(false);
    expect(config.general.consent_given).toBe(false);
    expect(config.general.monitor_mode).toBe("active");
    expect(config.voice.engine).toBe("local-gpu");
    expect(config.brain.provider).toBe("auto");
    expect(config.autonomy.level).toBe(2);
    expect(config.autonomy.allow_passwords).toBe(false);
    expect(config.autonomy.allow_payments).toBe(false);
    expect(config.autonomy.per_app_notes).toEqual([]);
    expect(config.appearance.theme).toBe("dark");
    expect(config.appearance.accent).toBe("amber");
    expect(config.appearance.chip_position).toBe("bottom");
    expect(config.appearance.control_frame_opacity).toBe(0.85);
    expect(config.appearance.response_linger_secs).toBe(0);
    expect(config.appearance.overlays).toEqual({
      chip: { x: 0.5, y: 0.7, scale: 1, opacity: 1, color: "" },
      answer: { x: 0.5, y: 0.36, scale: 1, opacity: 1, color: "" },
      listening: { x: 0.5, y: 0.896, scale: 1, opacity: 1, color: "" },
      confirm: { x: 0.88, y: 0.88, scale: 1, opacity: 1, color: "" },
      control_frame: { color: "", thickness: 1 },
    });
    // These defaults mirror pilot_settings::default_config().
    expect(config.voice.vad_threshold).toBe(0.012);
    expect(config.voice.silence_ms).toBe(900);
    expect(config.brain.opencode_password_file).toBe(
      "%USERPROFILE%\\.config\\opencode\\service.json",
    );
    expect(config.brain.openai_compatible_base_url).toBe("");
    expect(config.brain.ollama_url).toBe("");
    expect(config.autonomy.per_app_notes).toEqual([]);
    expect(config.mcp.enabled).toBe(true);
    expect(config.mcp.port).toBe(8766);
    expect(config.mcp.installed).toEqual([]);
    expect(config.debug).toEqual({ enabled: false, save_screenshots: true, max_traces: 20 });
  });

  it("fills missing fields from defaults", () => {
    const config = normalizeConfig({ general: { language: "cs" }, appearance: { theme: "light" } });
    expect(config.general.language).toBe("cs");
    expect(config.general.close_to_tray).toBe(true);
    expect(config.general.onboarding_completed).toBe(false);
    expect(config.general.consent_given).toBe(false);
    expect(config.appearance.theme).toBe("light");
    expect(config.voice.engine).toBe("local-gpu");
    expect(config.brain.openai_compatible_base_url).toBe("");
    expect(config.brain.ollama_url).toBe("");
    expect(config.mcp.port).toBe(8766);
    expect(config.voice.microphone_device).toBe("");
  });

  it("preserves valid consent flags and brain URLs while rejecting wrong types", () => {
    const config = normalizeConfig({
      general: { consent_given: true, onboarding_completed: "yes" },
      brain: { openai_compatible_base_url: "http://127.0.0.1:1234/v1", ollama_url: 42 },
    });
    expect(config.general.consent_given).toBe(true);
    expect(config.general.onboarding_completed).toBe(false);
    expect(config.brain.openai_compatible_base_url).toBe("http://127.0.0.1:1234/v1");
    expect(config.brain.ollama_url).toBe("");
  });

  it("clamps ranges, normalises per-app notes and rejects unknown enum values", () => {
    const config = normalizeConfig({
      voice: { engine: "unknown-engine", vad_threshold: 5, silence_ms: 10, local_model: "huge" },
      autonomy: {
        level: 9,
        per_app_notes: [
          { app: "Outlook", note: " Be careful " },
          { app: "", note: "dropped" },
          { app: 3, note: "dropped" },
        ],
      },
      appearance: { theme: "neon", accent: "pink", control_frame_opacity: 5 },
      brain: { confirm_timeout_secs: 99999 },
      mcp: { port: 999999 },
      debug: { enabled: true, save_screenshots: "no", max_traces: 5000 },
    });
    expect(config.voice.engine).toBe("local-gpu");
    expect(config.voice.vad_threshold).toBe(0.2);
    expect(config.voice.silence_ms).toBe(200);
    expect(config.voice.local_model).toBe("small");
    expect(config.autonomy.level).toBe(2);
    expect(config.autonomy.per_app_notes).toEqual([{ app: "Outlook", note: "Be careful" }]);
    expect(config.appearance.theme).toBe("dark");
    expect(config.appearance.accent).toBe("amber");
    expect(config.appearance.control_frame_opacity).toBe(1);
    expect(config.brain.confirm_timeout_secs).toBe(300);
    expect(config.mcp.port).toBe(65535);
    expect(config.debug.enabled).toBe(true);
    expect(config.debug.save_screenshots).toBe(true);
    expect(config.debug.max_traces).toBe(100);
  });

  it("fills overlay layout defaults for legacy configs without overlays", () => {
    const config = normalizeConfig({
      appearance: {
        theme: "light",
        accent: "indigo",
        chip_position: "top",
        control_frame_opacity: 0.5,
      },
    });
    expect(config.appearance.theme).toBe("light");
    expect(config.appearance.accent).toBe("indigo");
    expect(config.appearance.chip_position).toBe("top");
    expect(config.appearance.control_frame_opacity).toBe(0.5);
    expect(config.appearance.overlays).toEqual(createDefaultConfig().appearance.overlays);

    const defaults = normalizeConfig({});
    expect(defaults.appearance.chip_position).toBe("bottom");
    expect(defaults.appearance.overlays).toEqual(createDefaultConfig().appearance.overlays);
  });

  it("normalises overlay layout ranges, partial entries and colours", () => {
    const config = normalizeConfig({
      appearance: {
        chip_position: "sideways",
        overlays: {
          chip: { x: 5, y: -2, scale: 9, opacity: 0.01, color: " #FF00aa " },
          listening: { x: Number.NaN, y: Infinity, scale: 0.1, opacity: 2, color: "red" },
          confirm: { color: "#ABCDEF" },
          control_frame: { color: "#12345", thickness: 10 },
        },
      },
    });
    const overlays = config.appearance.overlays;
    expect(overlays.chip).toEqual({
      x: 1,
      y: 0,
      scale: 1.6,
      opacity: 0.35,
      color: "#ff00aa",
    });
    expect(overlays.listening).toEqual({
      x: 0.5,
      y: 0.896,
      scale: 0.6,
      opacity: 1,
      color: "",
    });
    expect(overlays.confirm).toEqual({
      x: 0.88,
      y: 0.88,
      scale: 1,
      opacity: 1,
      color: "#abcdef",
    });
    expect(overlays.control_frame).toEqual({ color: "", thickness: 2 });
    expect(config.appearance.chip_position).toBe("bottom");
  });

  it("accepts valid overlay colours and rejects malformed ones", () => {
    const config = normalizeConfig({
      appearance: {
        overlays: {
          chip: { color: "#00ffAA" },
          listening: { color: "22d3ee" },
          confirm: { color: "#22d3e" },
          control_frame: { color: "#48C78E", thickness: 0.1 },
        },
      },
    });
    expect(config.appearance.overlays.chip.color).toBe("#00ffaa");
    expect(config.appearance.overlays.listening.color).toBe("");
    expect(config.appearance.overlays.confirm.color).toBe("");
    expect(config.appearance.overlays.control_frame).toEqual({
      color: "#48c78e",
      thickness: 0.5,
    });
  });
});

describe("brain provider spec helpers", () => {
  it("parses every stored form", () => {
    expect(parseBrainProvider("auto")).toEqual({ kind: "auto", model: "" });
    expect(parseBrainProvider("fake:demo")).toEqual({ kind: "fake:demo", model: "" });
    expect(parseBrainProvider("opencode:deepseek/deepseek-flash")).toEqual({
      kind: "opencode",
      model: "deepseek/deepseek-flash",
    });
    expect(parseBrainProvider("ollama:qwen3:8b")).toEqual({ kind: "ollama", model: "qwen3:8b" });
    expect(parseBrainProvider("nonsense")).toEqual({ kind: "auto", model: "" });
  });

  it("formats canonical specs with defaults for empty models", () => {
    expect(formatBrainProvider("auto", "ignored")).toBe("auto");
    expect(formatBrainProvider("fake:demo", "ignored")).toBe("fake:demo");
    expect(formatBrainProvider("opencode", "deepseek/deepseek-flash")).toBe(
      "opencode:deepseek/deepseek-flash",
    );
    expect(formatBrainProvider("openai", "  ")).toBe("openai:gpt-4o-mini");
    expect(effectiveBrainModel("deepseek", "")).toBe("deepseek-chat");
    expect(providerKindNeedsModel("auto")).toBe(false);
    expect(providerKindNeedsModel("openrouter")).toBe(true);
  });
});
