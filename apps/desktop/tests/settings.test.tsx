import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { backend, mockBackend } from "../src/lib/backend";
import { createDefaultConfig } from "../src/lib/defaults";
import { README_URL, type PilotConfig } from "../src/lib/types";
import { clipboardWrites } from "./helpers";

interface RenderAppOptions {
  onboarded?: boolean;
  checkUpdatesOnStart?: boolean;
}

async function renderApp(options: RenderAppOptions = {}): Promise<void> {
  const { onboarded = true, checkUpdatesOnStart } = options;
  if (onboarded) {
    // Existing settings tests start from an already-consented fixture so the
    // first-run onboarding gate does not block them.
    const fixture = createDefaultConfig();
    fixture.general.consent_given = true;
    fixture.general.onboarding_completed = true;
    if (checkUpdatesOnStart !== undefined) {
      fixture.general.check_updates_on_start = checkUpdatesOnStart;
    }
    await mockBackend.saveConfig(fixture);
  }
  render(<App />);
  await screen.findByRole("heading", { level: 1, name: "General" });
}

function navigate(name: string): void {
  const nav = screen.getByRole("navigation");
  fireEvent.click(within(nav).getByRole("button", { name }));
}

function lastSaved(spy: { mock: { calls: unknown[][] } }): PilotConfig | undefined {
  const calls = spy.mock.calls;
  return calls.length > 0 ? (calls[calls.length - 1]?.[0] as PilotConfig) : undefined;
}

describe("Pilot Settings shell", () => {
  it("renders the General page in English with the mock backend", async () => {
    await renderApp();

    expect(screen.getByRole("heading", { level: 1, name: "General" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: /English/ })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("radio", { name: /Čeština/ })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByText("Updates")).toBeInTheDocument();
    expect(screen.getAllByText("v0.2.3").length).toBeGreaterThan(0);
    expect(screen.getByTestId("status-pill")).toHaveAttribute("data-status", "idle");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.dataset.accent).toBe("amber");
  });

  it("switches language immediately and persists it via save_config", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();

    fireEvent.click(screen.getByRole("radio", { name: /Čeština/ }));

    expect(screen.getByRole("heading", { level: 1, name: "Obecné" })).toBeInTheDocument();
    expect(within(screen.getByRole("navigation")).getByRole("button", { name: "Hlas" })).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("cs");
    expect(document.title).toBe("Nastavení Pilotu");

    await waitFor(() => {
      expect(lastSaved(saveSpy)?.general.language).toBe("cs");
    });
    await waitFor(() => {
      expect(screen.getByTestId("save-state")).toHaveAttribute("data-state", "saved");
    });
    expect(screen.getByTestId("save-state")).toHaveTextContent("Uloženo");

    // Switch back to English from the Czech UI ("English" label stays the same).
    fireEvent.click(screen.getByRole("radio", { name: /^English/ }));
    expect(screen.getByRole("heading", { level: 1, name: "General" })).toBeInTheDocument();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.general.language).toBe("en");
    });
  });

  it("navigates through every section", async () => {
    await renderApp();
    const sections: [string, string][] = [
      ["Voice", "Speech recognition engine"],
      ["Brain & Integrations", "Model provider"],
      ["MCP & Tools", "MCP server"],
      ["Autonomy & Safety", "Autonomy level"],
      ["Appearance", "Theme"],
      ["About & Diagnostics", "Diagnostics"],
      ["General", "Language"],
    ];
    for (const [label, probe] of sections) {
      navigate(label);
      expect(await screen.findByRole("heading", { level: 1, name: label })).toBeInTheDocument();
      expect(screen.getByText(probe)).toBeInTheDocument();
    }
  });

  it("changes autonomy level, gates safety switches and persists via save_config", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("Autonomy & Safety");

    const passwords = screen.getByRole("switch", { name: "Type into password fields" });
    const send = screen.getByRole("switch", { name: "Send without confirmation" });
    const payments = screen.getByRole("switch", { name: "Allow payments" });

    // Level 2 (Cautious) is the default and locks the optional switches.
    expect(screen.getByRole("radio", { name: /Cautious/ })).toHaveAttribute("aria-checked", "true");
    expect(passwords).toBeDisabled();
    expect(send).toBeDisabled();
    expect(payments).toBeDisabled();
    // Both "passwords" and "send without confirmation" are locked below level 3.
    expect(screen.getAllByText("Available from level 3 (Independent).")).toHaveLength(2);
    expect(screen.getByText("Available only at level 4 (Full autonomy).")).toBeInTheDocument();

    // Level 3 unlocks passwords and sending, but not payments.
    fireEvent.click(screen.getByRole("radio", { name: /Independent/ }));
    expect(passwords).toBeEnabled();
    expect(send).toBeEnabled();
    expect(payments).toBeDisabled();

    fireEvent.click(passwords);
    expect(passwords).toHaveAttribute("aria-checked", "true");
    expect(screen.getByText(/Pilot can now type into password fields/)).toBeInTheDocument();

    fireEvent.click(send);
    expect(send).toHaveAttribute("aria-checked", "true");

    // Level 4: payments unlock; send is always on; passwords stay enabled.
    fireEvent.click(screen.getByRole("radio", { name: /Full autonomy/ }));
    expect(payments).toBeEnabled();
    expect(send).toBeDisabled();
    expect(send).toHaveAttribute("aria-checked", "true");
    expect(screen.getByText("Always on at level 4 (Full autonomy).")).toBeInTheDocument();

    fireEvent.click(payments);
    expect(payments).toHaveAttribute("aria-checked", "true");
    expect(screen.getByText(/Money can leave your account/)).toBeInTheDocument();

    await waitFor(() => {
      const saved = lastSaved(saveSpy);
      expect(saved?.autonomy.level).toBe(4);
      expect(saved?.autonomy.allow_passwords).toBe(true);
      expect(saved?.autonomy.allow_payments).toBe(true);
      // The opt-in send toggle chosen at level 3 is preserved in the config.
      expect(saved?.autonomy.allow_send_without_confirm).toBe(true);
    });

    // Dropping to level 0 clears optional permissions again.
    fireEvent.click(screen.getByRole("radio", { name: /Prepare/ }));
    await waitFor(() => {
      const saved = lastSaved(saveSpy);
      expect(saved?.autonomy.level).toBe(0);
      expect(saved?.autonomy.allow_passwords).toBe(false);
      expect(saved?.autonomy.allow_payments).toBe(false);
      expect(saved?.autonomy.allow_send_without_confirm).toBe(false);
    });

    // Raising back and toggling, then "Reset to defaults" restores level 2.
    fireEvent.click(screen.getByRole("radio", { name: /Cautious/ }));
    fireEvent.click(screen.getByRole("radio", { name: /Full autonomy/ }));
    fireEvent.click(screen.getByRole("switch", { name: "Allow payments" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));

    expect(screen.getByText("Autonomy settings were reset to defaults.")).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: /Cautious/ })).toHaveAttribute("aria-checked", "true");
    await waitFor(() => {
      const saved = lastSaved(saveSpy);
      expect(saved?.autonomy).toEqual(createDefaultConfig().autonomy);
    });
  });

  it("adds and removes per-app notes in autonomy.per_app_notes", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("Autonomy & Safety");

    expect(screen.getByText(/No per-app notes yet/)).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("App name"), {
      target: { value: "Microsoft Outlook" },
    });
    fireEvent.change(screen.getByLabelText("Note"), {
      target: { value: "Never auto-send to external domains" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add note" }));

    expect(screen.getByText("Microsoft Outlook")).toBeInTheDocument();
    expect(screen.getByText("Never auto-send to external domains")).toBeInTheDocument();

    await waitFor(() => {
      expect(lastSaved(saveSpy)?.autonomy.per_app_notes).toEqual([
        { app: "Microsoft Outlook", note: "Never auto-send to external domains" },
      ]);
    });

    fireEvent.click(
      screen.getByRole("button", { name: "Remove note for Microsoft Outlook" }),
    );
    expect(screen.queryByText("Microsoft Outlook")).not.toBeInTheDocument();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.autonomy.per_app_notes).toEqual([]);
    });
  });

  it("reveals conditional cloud fields in Voice and saves engine + secret", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("Voice");

    expect(screen.getByRole("radio", { name: /Local GPU/ })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByText("Recommended")).toBeInTheDocument();
    expect(screen.getByLabelText("Local model")).toBeInTheDocument();
    expect(screen.queryByLabelText("API base URL")).not.toBeInTheDocument();

    // Switch to Cloud HTTP → local fields disappear, cloud fields appear.
    fireEvent.click(screen.getByRole("radio", { name: /Cloud HTTP/ }));
    expect(screen.getByLabelText("API base URL")).toBeInTheDocument();
    expect(screen.getByLabelText("Transcription model")).toBeInTheDocument();
    expect(screen.queryByLabelText("Local model")).not.toBeInTheDocument();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.voice.engine).toBe("cloud-http");
    });

    fireEvent.change(screen.getByLabelText("API base URL"), {
      target: { value: "https://api.openai.com/v1" },
    });
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.voice.cloud_http_base_url).toBe("https://api.openai.com/v1");
    });

    // API key goes through the secret store, not save_config.
    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "sk-test-123" } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    expect(await screen.findByText("Configured")).toBeInTheDocument();
    await waitFor(async () => {
      expect(await backend.secretExists("stt_cloud_http_api_key")).toBe(true);
    });
    expect(JSON.stringify(lastSaved(saveSpy))).not.toContain("sk-test-123");

    // Live test opens the microphone in the runtime and streams updates back.
    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));
    expect(await screen.findByText("Listening — speak now…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop test" })).toBeInTheDocument();

    act(() => {
      mockBackend.emitSttTest({
        state: "listening",
        active: true,
        partial: "testovací přepis",
        elapsed_ms: 1200,
      });
    });
    expect(screen.getByTestId("stt-test-partial")).toHaveTextContent("testovací přepis");

    act(() => {
      mockBackend.emitSttTest({
        state: "done",
        active: false,
        final_text: "Testovací přepis.",
        partial: "Testovací přepis.",
        record_ms: 2100,
        latency_ms: 420,
        elapsed_ms: 2600,
      });
    });
    expect(await screen.findByTestId("stt-test-final")).toHaveTextContent("Testovací přepis.");
    expect(screen.getByTestId("stt-test-stats")).toHaveTextContent(
      "Recording 2.1 s · Final transcript 0.42 s",
    );
    expect(screen.getByRole("button", { name: "Test speech recognition" })).toBeInTheDocument();

    // Hybrid shows the final engine selector plus streaming partial fields.
    fireEvent.click(screen.getByRole("radio", { name: /Hybrid/ }));
    expect(screen.getByLabelText("Final transcription engine")).toBeInTheDocument();
    expect(screen.getByText("Streaming partials (cloud)")).toBeInTheDocument();
    expect(screen.getByLabelText("Streaming model")).toBeInTheDocument();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.voice.engine).toBe("hybrid");
    });
  });

  it("formats brain.provider from provider + model and tests the connection", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("Brain & Integrations");

    expect(screen.getByLabelText("Provider")).toHaveValue("auto");
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent("auto");
    expect(screen.getByLabelText("OpenCode URL")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "openai" } });
    expect(screen.getByLabelText("Model")).toHaveValue("gpt-4o-mini");
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent("openai:gpt-4o-mini");
    expect(screen.getByLabelText("OpenAI API key")).toBeInTheDocument();
    expect(screen.queryByLabelText("OpenCode URL")).not.toBeInTheDocument();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.brain.provider).toBe("openai:gpt-4o-mini");
    });

    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "gpt-4.1-mini" } });
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent("openai:gpt-4.1-mini");
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.brain.provider).toBe("openai:gpt-4.1-mini");
    });

    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    const testHeading = await screen.findByText("Connection check passed");
    expect(testHeading.closest('[role="status"]')).toHaveTextContent("openai:gpt-4.1-mini");

    // OpenCode builds the provider/model form.
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "opencode" } });
    expect(screen.getByLabelText("Model")).toHaveValue("deepseek/deepseek-flash");
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent(
      "opencode:deepseek/deepseek-flash",
    );
    expect(screen.getByLabelText("OpenCode URL")).toBeInTheDocument();
    expect(screen.getByLabelText("OpenCode service.json path")).toBeInTheDocument();

    // Ollama and fake:demo need no API key.
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "ollama" } });
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent("ollama:qwen3:8b");
    expect(screen.getByLabelText("Ollama URL")).toHaveAttribute(
      "placeholder",
      "http://127.0.0.1:11434/v1",
    );
    expect(screen.getAllByText(/OLLAMA_BASE_URL/).length).toBeGreaterThan(0);
    fireEvent.change(screen.getByLabelText("Ollama URL"), {
      target: { value: "http://127.0.0.1:11435/v1" },
    });
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.brain.ollama_url).toBe("http://127.0.0.1:11435/v1");
    });

    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "fake:demo" } });
    expect(screen.getByTestId("brain-provider-spec")).toHaveTextContent("fake:demo");
    expect(screen.queryByLabelText("Model")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Ollama URL")).not.toBeInTheDocument();

    await waitFor(() => {
      expect(lastSaved(saveSpy)?.brain.provider).toBe("fake:demo");
    });

    // OpenAI-compatible exposes its base URL field (env fallback documented).
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "openai-compatible" } });
    const baseUrl = screen.getByLabelText("OpenAI-compatible base URL");
    expect(baseUrl).toHaveValue("");
    expect(baseUrl).toHaveAttribute("placeholder", "http://127.0.0.1:1234/v1");
    expect(screen.getAllByText(/PILOT_OPENAI_BASE_URL/).length).toBeGreaterThan(0);
    expect(screen.getByText(/Settings field above/)).toBeInTheDocument();
    fireEvent.change(baseUrl, { target: { value: "http://127.0.0.1:1234/v1" } });
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.brain.openai_compatible_base_url).toBe(
        "http://127.0.0.1:1234/v1",
      );
    });
  });

  it("provides MCP snippets with copy buttons, tabs and token generation", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("MCP & Tools");

    expect(screen.getByTestId("mcp-endpoint")).toHaveTextContent("http://127.0.0.1:8766/mcp");
    expect(screen.getAllByText(/tray app/i).length).toBeGreaterThan(0);
    expect(screen.getAllByText(/Authorization: Bearer <token>/).length).toBeGreaterThan(0);

    const snippet = screen.getByTestId("mcp-snippet");
    expect(snippet).toHaveTextContent("claude mcp add pilot -- pilot mcp");

    const copyButton = screen.getByRole("button", { name: "Copy snippet" });
    fireEvent.click(copyButton);
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Copied" })).toBeInTheDocument();
    });
    expect(clipboardWrites).toContain("claude mcp add pilot -- pilot mcp");

    // Tabs switch the snippet content.
    fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
    expect(screen.getByTestId("mcp-snippet").textContent).toContain("[mcp_servers.pilot]");
    expect(screen.getByTestId("mcp-snippet").textContent).toContain('args = ["mcp"]');

    fireEvent.click(screen.getByRole("tab", { name: "Cursor" }));
    const cursorConfig = JSON.parse(screen.getByTestId("mcp-snippet").textContent ?? "{}") as {
      mcpServers: { pilot: { command: string; args: string[] } };
    };
    expect(cursorConfig.mcpServers.pilot).toEqual({ command: "pilot", args: ["mcp"] });

    fireEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
    expect(screen.getByTestId("mcp-snippet")).toHaveTextContent("claude mcp add pilot -- pilot mcp");

    // Tools list is documented.
    for (const tool of [
      "pilot_run_task",
      "pilot_task_status",
      "pilot_tasks",
      "pilot_stop",
      "pilot_health",
    ]) {
      expect(screen.getByText(tool)).toBeInTheDocument();
    }

    // Token generation stores a secret and reveals the token once.
    expect(screen.getByText("No token yet")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Generate token" }));
    expect(await screen.findByText("Token configured")).toBeInTheDocument();
    const tokenInput = (await screen.findByLabelText("Access token")) as HTMLInputElement;
    expect(tokenInput.value).toMatch(/^pilot_[0-9a-f]{48}$/);
    await waitFor(async () => {
      expect(await backend.secretExists("mcp_token")).toBe(true);
    });

    fireEvent.click(screen.getByRole("button", { name: "Copy token" }));
    await waitFor(() => {
      expect(clipboardWrites).toContain(tokenInput.value);
    });

    // The server is enabled by default; disabling it locks the port again.
    const portInput = screen.getByLabelText("Server port");
    expect(portInput).toBeEnabled();
    fireEvent.click(screen.getByRole("switch", { name: "Enable MCP server" }));
    expect(portInput).toBeDisabled();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.mcp.enabled).toBe(false);
    });
    fireEvent.click(screen.getByRole("switch", { name: "Enable MCP server" }));
    expect(portInput).toBeEnabled();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.mcp.enabled).toBe(true);
    });

    fireEvent.click(screen.getByRole("switch", { name: "Allow drive mode" }));
    expect(screen.getByText(/Drive mode gives connected agents/)).toBeInTheDocument();
    expect(screen.getByTestId("mcp-snippet")).toHaveTextContent(
      "claude mcp add pilot -- pilot mcp --allow-drive",
    );
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.mcp.allow_drive).toBe(true);
    });
  });

  it("builds HTTP MCP snippets with placeholder, configured port and revealed token", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("MCP & Tools");

    fireEvent.click(screen.getByRole("button", { name: "HTTP" }));
    expect(screen.getByRole("button", { name: "HTTP" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("mcp-endpoint")).toHaveTextContent("http://127.0.0.1:8766/mcp");
    expect(screen.getByTestId("mcp-snippet")).toHaveTextContent(
      'claude mcp add --transport http pilot http://127.0.0.1:8766/mcp --header "Authorization: Bearer <token>"',
    );
    expect(screen.getByText(/uses <token> as a placeholder/)).toBeInTheDocument();

    // Port changes are substituted into the endpoint and snippet.
    fireEvent.change(screen.getByLabelText("Server port"), { target: { value: "9100" } });
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.mcp.port).toBe(9100);
    });
    expect(screen.getByTestId("mcp-endpoint")).toHaveTextContent("http://127.0.0.1:9100/mcp");
    expect(screen.getByTestId("mcp-snippet")).toHaveTextContent("http://127.0.0.1:9100/mcp");

    // Codex/Cursor HTTP JSON shape.
    fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
    expect(JSON.parse(screen.getByTestId("mcp-snippet").textContent ?? "{}")).toEqual({
      url: "http://127.0.0.1:9100/mcp",
      headers: { Authorization: "Bearer <token>" },
    });
    fireEvent.click(screen.getByRole("tab", { name: "Cursor" }));
    expect(JSON.parse(screen.getByTestId("mcp-snippet").textContent ?? "{}")).toEqual({
      url: "http://127.0.0.1:9100/mcp",
      headers: { Authorization: "Bearer <token>" },
    });

    // Generating a token substitutes it into every HTTP snippet.
    fireEvent.click(screen.getByRole("button", { name: "Generate token" }));
    expect(await screen.findByText("Token configured")).toBeInTheDocument();
    const tokenInput = (await screen.findByLabelText("Access token")) as HTMLInputElement;
    const token = tokenInput.value;
    expect(token).toMatch(/^pilot_[0-9a-f]{48}$/);
    expect(JSON.parse(screen.getByTestId("mcp-snippet").textContent ?? "{}")).toEqual({
      url: "http://127.0.0.1:9100/mcp",
      headers: { Authorization: `Bearer ${token}` },
    });
    expect(screen.queryByText(/uses <token> as a placeholder/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
    expect(screen.getByTestId("mcp-snippet").textContent).toBe(
      `claude mcp add --transport http pilot http://127.0.0.1:9100/mcp --header "Authorization: Bearer ${token}"`,
    );
    fireEvent.click(screen.getByRole("button", { name: "Copy snippet" }));
    await waitFor(() => {
      expect(clipboardWrites).toContain(
        `claude mcp add --transport http pilot http://127.0.0.1:9100/mcp --header "Authorization: Bearer ${token}"`,
      );
    });

    // Stdio snippets remain available and unchanged.
    fireEvent.click(screen.getByRole("button", { name: "Stdio" }));
    expect(screen.getByTestId("mcp-snippet")).toHaveTextContent("claude mcp add pilot -- pilot mcp");
  });

  it("updates theme, accent and overlay preview attributes immediately", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderApp();
    navigate("Appearance");

    const root = document.documentElement;
    const themeGroup = screen.getByRole("radiogroup", { name: "Theme" });
    const accentGroup = screen.getByRole("radiogroup", { name: "Accent colour" });

    expect(themeGroup).toBeInTheDocument();
    expect(within(themeGroup).getByRole("radio", { name: /^Dark/ })).toHaveAttribute(
      "aria-checked",
      "true",
    );

    // Theme → Light updates data-theme on <html> and saves.
    fireEvent.click(within(themeGroup).getByRole("radio", { name: /^Light/ }));
    expect(root.dataset.theme).toBe("light");
    expect(root.dataset.themePreference).toBe("light");
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.appearance.theme).toBe("light");
    });

    // Theme → System resolves via prefers-color-scheme (stubbed to light).
    fireEvent.click(within(themeGroup).getByRole("radio", { name: /^System/ }));
    expect(root.dataset.themePreference).toBe("system");
    expect(root.dataset.theme).toBe("light");

    // Back to Dark.
    fireEvent.click(within(themeGroup).getByRole("radio", { name: /^Dark/ }));
    expect(root.dataset.theme).toBe("dark");
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.appearance.theme).toBe("dark");
    });
    await waitFor(() => {
      expect(screen.getByTestId("save-state")).toHaveAttribute("data-state", "saved");
    });

    // Accent swatch updates data-accent and saves.
    fireEvent.click(within(accentGroup).getByRole("radio", { name: "Indigo" }));
    expect(root.dataset.accent).toBe("indigo");
    expect(within(accentGroup).getByRole("radio", { name: "Indigo" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.appearance.accent).toBe("indigo");
    });

    // Chip position moves the preview chip.
    const chip = screen.getByTestId("preview-chip");
    expect(chip).toHaveAttribute("data-position", "bottom");
    fireEvent.click(
      within(screen.getByRole("radiogroup", { name: "Response chip position" })).getByRole(
        "radio",
        { name: "Top" },
      ),
    );
    expect(chip).toHaveAttribute("data-position", "top");
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.appearance.chip_position).toBe("top");
    });

    // Listening animation toggle hides the preview pill.
    expect(screen.getByTestId("preview-listening")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("switch", { name: "Listening animation" }));
    expect(screen.queryByTestId("preview-listening")).not.toBeInTheDocument();

    // Control frame opacity slider updates the preview glow.
    const frame = screen.getByTestId("preview-control-frame");
    expect(frame).toHaveAttribute("data-opacity", "0.85");
    const opacitySlider = screen.getByRole("slider", { name: "Control frame opacity" });
    fireEvent.change(opacitySlider, { target: { value: "0.5" } });
    expect(screen.getByTestId("preview-control-frame")).toHaveAttribute("data-opacity", "0.5");
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.appearance.control_frame_opacity).toBe(0.5);
    });

    // Turning the frame off removes it and disables the opacity slider.
    fireEvent.click(screen.getByRole("switch", { name: "Control frame" }));
    expect(screen.queryByTestId("preview-control-frame")).not.toBeInTheDocument();
    expect(screen.getByRole("slider", { name: "Control frame opacity" })).toBeDisabled();
    await waitFor(() => {
      const saved = lastSaved(saveSpy)?.appearance;
      expect(saved?.control_frame).toBe(false);
      expect(saved?.listening_animation).toBe(false);
    });
  });

  it("checks for updates and runs the install flow", async () => {
    await renderApp({ checkUpdatesOnStart: false });

    expect(screen.getByText(/Run a check to see whether/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(await screen.findByText("Update available: Pilot 0.3.0")).toBeInTheDocument();
    expect(screen.getByText("Release notes")).toBeInTheDocument();
    expect(screen.getByText(/Faster local speech recognition/)).toBeInTheDocument();
    expect(screen.getByText(/Pilot-Setup-0\.3\.0\.exe/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Download & install" }));
    expect(
      await screen.findByText(
        "Update installer started. Pilot may close while updating — open it again from the tray afterwards.",
      ),
    ).toBeInTheDocument();
  });

  it("reflects runtime status and toggles listening from the sidebar", async () => {
    await renderApp();
    const pill = screen.getByTestId("status-pill");
    expect(pill).toHaveAttribute("data-status", "idle");
    expect(within(pill).getByText("Idle")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Resume listening" }));
    await waitFor(() => {
      expect(screen.getByTestId("status-pill")).toHaveAttribute("data-status", "listening");
    });
    expect(within(screen.getByTestId("status-pill")).getByText("Listening")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pause listening" }));
    await waitFor(() => {
      expect(screen.getByTestId("status-pill")).toHaveAttribute("data-status", "idle");
    });
  });

  it("checks for updates once on startup when enabled", async () => {
    const checkSpy = vi.spyOn(backend, "checkUpdate");
    await renderApp();

    expect(await screen.findByText("Update available: Pilot 0.3.0")).toBeInTheDocument();
    await waitFor(() => {
      expect(checkSpy).toHaveBeenCalledTimes(1);
    });

    // Interacting with settings must not trigger another startup check.
    fireEvent.click(screen.getByRole("radio", { name: /Čeština/ }));
    await waitFor(() => {
      expect(screen.getByTestId("save-state")).toHaveAttribute("data-state", "saved");
    });
    expect(checkSpy).toHaveBeenCalledTimes(1);
  });

  it("skips the startup update check when disabled", async () => {
    const checkSpy = vi.spyOn(backend, "checkUpdate");
    await renderApp({ checkUpdatesOnStart: false });

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80));
    });
    expect(checkSpy).not.toHaveBeenCalled();
    expect(screen.getByText(/Run a check to see whether/)).toBeInTheDocument();
  });

  it("reacts to the tray Check for Updates event by opening General and checking", async () => {
    await renderApp({ checkUpdatesOnStart: false });
    navigate("Voice");
    expect(screen.getByRole("heading", { level: 1, name: "Voice" })).toBeInTheDocument();

    await act(async () => {
      mockBackend.emitCheckUpdates();
    });

    expect(await screen.findByRole("heading", { level: 1, name: "General" })).toBeInTheDocument();
    expect(await screen.findByText("Update available: Pilot 0.3.0")).toBeInTheDocument();
  });

  it("shows a save error with retry instead of losing changes", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig").mockRejectedValueOnce(new Error("Disk is full"));
    await renderApp();

    fireEvent.click(screen.getByRole("switch", { name: "Start with Windows" }));
    await waitFor(() => {
      expect(screen.getByTestId("save-state")).toHaveAttribute("data-state", "error");
    });
    expect(screen.getByText("Couldn't save changes")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => {
      expect(screen.getByTestId("save-state")).toHaveAttribute("data-state", "saved");
    });
    expect(saveSpy).toHaveBeenCalledTimes(2);
    expect(lastSaved(saveSpy)?.general.start_with_windows).toBe(true);
  });

  it("shows diagnostics and opens external locations on the About page", async () => {
    const openFolderSpy = vi.spyOn(backend, "openConfigFolder");
    const openUrlSpy = vi.spyOn(backend, "openUrl");
    await renderApp();
    navigate("About & Diagnostics");

    expect(await screen.findByText("Diagnostics")).toBeInTheDocument();
    const lines = await screen.findByTestId("diagnostics-lines");
    expect(lines).toHaveTextContent("web preview (mock backend)");
    expect(lines).toHaveTextContent("Update repository: erikibolya/pilot");
    expect(screen.getAllByText(/%APPDATA%\\Pilot\\config\.json/).length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: "Open config folder" }));
    await waitFor(() => {
      expect(openFolderSpy).toHaveBeenCalledTimes(1);
    });

    fireEvent.click(screen.getByRole("button", { name: "Open README" }));
    await waitFor(() => {
      expect(openUrlSpy).toHaveBeenCalledWith(README_URL);
    });
  });
});
