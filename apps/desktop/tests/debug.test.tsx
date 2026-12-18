import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { backend, mockBackend } from "../src/lib/backend";
import { createDefaultConfig } from "../src/lib/defaults";
import type { PilotConfig } from "../src/lib/types";
import { clipboardWrites } from "./helpers";

async function renderOnboarded(): Promise<void> {
  const fixture = createDefaultConfig();
  fixture.general.consent_given = true;
  fixture.general.onboarding_completed = true;
  fixture.general.check_updates_on_start = false;
  await mockBackend.saveConfig(fixture);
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

describe("Debug & Logs page", () => {
  it("toggles debug tracing settings and persists them", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await renderOnboarded();
    navigate("Debug & Logs");

    expect(screen.getByRole("heading", { level: 1, name: "Debug & Logs" })).toBeInTheDocument();
    expect(screen.getByText("Debug tracing")).toBeInTheDocument();
    expect(screen.getByText(/Traces may contain sensitive content/)).toBeInTheDocument();

    const enable = screen.getByRole("switch", { name: "Enable task tracing" });
    const screenshots = screen.getByRole("switch", { name: "Save screenshots" });
    const keep = screen.getByRole("slider", { name: "Traces to keep" });
    expect(enable).not.toBeChecked();
    expect(screenshots).toBeDisabled();
    expect(keep).toBeDisabled();

    fireEvent.click(enable);
    expect(enable).toBeChecked();
    expect(screenshots).toBeEnabled();
    expect(keep).toBeEnabled();
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.debug.enabled).toBe(true);
    });

    fireEvent.click(screenshots);
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.debug.save_screenshots).toBe(false);
    });

    fireEvent.change(keep, { target: { value: "35" } });
    await waitFor(() => {
      expect(lastSaved(saveSpy)?.debug.max_traces).toBe(35);
    });
  });

  it("lists traces, builds a report with a user note and copies it", async () => {
    mockBackend.seedDebugTrace({
      id: "trace-1766000000000-000",
      created_at_ms: 1766000000000,
      instruction: "otevři gmail a otevři mi první email",
      outcome: "done",
      summary: "Otevřel jsem Gmail a první e-mail.",
      event_count: 14,
      screenshots: ["screenshots/01-initial.jpg"],
      dir: "C:\\Users\\eriki\\AppData\\Roaming\\Pilot\\traces\\trace-1766000000000-000",
    });
    await renderOnboarded();
    navigate("Debug & Logs");

    const traceButton = await screen.findByRole("button", {
      name: /otevři gmail a otevři mi první email/,
    });
    expect(traceButton).toHaveAttribute("aria-pressed", "true");
    expect(within(traceButton).getByText("done")).toBeInTheDocument();
    expect(within(traceButton).getByText(/Events: 14/)).toBeInTheDocument();
    expect(within(traceButton).getByText(/Screenshots: 1/)).toBeInTheDocument();

    const report = await screen.findByTestId("debug-report");
    await waitFor(() => {
      expect(report).toHaveTextContent("# Pilot debug report (browser preview mock)");
      expect(report).toHaveTextContent("otevři gmail a otevři mi první email");
    });

    fireEvent.change(screen.getByLabelText("What went wrong? (included in the report)"), {
      target: { value: "Neotevřel první e-mail, ale tvrdil že ano." },
    });
    fireEvent.click(screen.getByRole("button", { name: "Build report" }));
    await waitFor(() => {
      expect(screen.getByTestId("debug-report")).toHaveTextContent(
        "User note (what went wrong): Neotevřel první e-mail, ale tvrdil že ano.",
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Copy report" }));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Report copied" })).toBeInTheDocument();
    });
    expect(clipboardWrites.at(-1)).toContain("Neotevřel první e-mail, ale tvrdil že ano.");
    expect(clipboardWrites.at(-1)).toContain("screenshots/01-initial.jpg");
  });

  it("opens the traces folder and shows the path", async () => {
    const openSpy = vi.spyOn(backend, "openDebugFolder");
    await renderOnboarded();
    navigate("Debug & Logs");

    fireEvent.click(screen.getByRole("button", { name: "Open traces folder" }));
    await waitFor(() => expect(openSpy).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/%APPDATA%\\Pilot\\traces/)).toBeInTheDocument();
  });

  it("shows an empty state and refreshes when traces appear", async () => {
    await renderOnboarded();
    navigate("Debug & Logs");

    expect(
      await screen.findByText(/No traces yet\. Enable task tracing, reproduce the problem/),
    ).toBeInTheDocument();

    mockBackend.seedDebugTrace({
      id: "trace-1766000001000-000",
      created_at_ms: 1766000001000,
      instruction: "nový úkol",
      outcome: "error",
      summary: "Chyba modelu",
      event_count: 3,
      screenshots: [],
      dir: "C:\\traces\\trace-1766000001000-000",
    });
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    expect(
      await screen.findByRole("button", { name: /nový úkol/ }),
    ).toBeInTheDocument();
    expect(screen.getByText("Chyba modelu")).toBeInTheDocument();
  });

  it("auto-selects the newest trace when the list refreshes", async () => {
    mockBackend.seedDebugTrace({
      id: "trace-1766000000000-000",
      created_at_ms: 1766000000000,
      instruction: "starý úkol",
      outcome: "done",
      summary: "Staré",
      event_count: 2,
      screenshots: [],
      dir: "C:\\traces\\old",
    });
    await renderOnboarded();
    navigate("Debug & Logs");
    expect(
      await screen.findByTestId("debug-report"),
    ).toHaveTextContent("starý úkol");

    mockBackend.seedDebugTrace({
      id: "trace-1766000005000-000",
      created_at_ms: 1766000005000,
      instruction: "nový gmail úkol",
      outcome: "done",
      summary: "Nové",
      event_count: 5,
      screenshots: [],
      dir: "C:\\traces\\new",
    });
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() => {
      expect(screen.getByTestId("debug-report")).toHaveTextContent("nový gmail úkol");
    });
    const newestButton = screen.getByRole("button", { name: /nový gmail úkol/ });
    expect(newestButton).toHaveAttribute("aria-pressed", "true");
  });

  it("renders the page in Czech", async () => {
    await renderOnboarded();
    fireEvent.click(screen.getByRole("radio", { name: /Čeština/ }));
    navigate("Debug a logy");

    expect(await screen.findByRole("heading", { level: 1, name: "Debug a logy" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Zapnout zaznamenávání úkolů" })).toBeInTheDocument();
    expect(screen.getByText(/Trace mohou obsahovat citlivý obsah/)).toBeInTheDocument();
  });
});
