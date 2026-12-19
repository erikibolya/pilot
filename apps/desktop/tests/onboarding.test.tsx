import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { backend, mockBackend } from "../src/lib/backend";
import { createDefaultConfig } from "../src/lib/defaults";
import { README_URL, type PilotConfig } from "../src/lib/types";

async function prepareFirstRun(): Promise<void> {
  const config = createDefaultConfig();
  config.general.check_updates_on_start = false;
  config.general.consent_given = false;
  config.general.onboarding_completed = false;
  await mockBackend.saveConfig(config);
}

async function showOnboarding(): Promise<void> {
  await prepareFirstRun();
  render(<App />);
  await screen.findByRole("heading", { level: 1, name: "Welcome to Pilot" });
}

describe("First-run consent and onboarding gate", () => {
  it("blocks the settings shell and explains exactly what is sent", async () => {
    await showOnboarding();

    const dialog = screen.getByRole("dialog", { name: "Welcome to Pilot" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(screen.getByTestId("onboarding-overlay")).toHaveAttribute("data-theme", "dark");

    expect(screen.getByText(/voice transcript and your request text/)).toBeInTheDocument();
    expect(screen.getByText(/screenshot of the primary monitor/)).toBeInTheDocument();
    expect(
      screen.getByText(/local OpenCode on this computer, or the cloud provider you configure/),
    ).toBeInTheDocument();
    expect(screen.getByText(/only if you select one/)).toBeInTheDocument();
    expect(screen.getByText(/Windows Credential Manager/)).toBeInTheDocument();
    expect(screen.getByText("No telemetry")).toBeInTheDocument();
    expect(screen.getByText(/Esc Esc/)).toBeInTheDocument();
    expect(screen.getByText(/always confirmed first/)).toBeInTheDocument();

    // The settings shell stays mounted behind the gate but is inert/hidden.
    const shell = screen.getByTestId("app-shell");
    expect(shell).toHaveAttribute("aria-hidden", "true");
    expect(shell).toHaveAttribute("inert");
    expect(screen.queryByRole("heading", { level: 1, name: "General" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Voice" })).not.toBeInTheDocument();

    expect(
      screen.getByRole("button", { name: "I agree — enable Pilot" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Keep paused" })).toBeInTheDocument();
  });

  it("switches language on onboarding and saves it together with consent", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    await showOnboarding();

    fireEvent.click(screen.getByRole("button", { name: "Čeština" }));
    expect(
      screen.getByRole("heading", { level: 1, name: "Vítejte v Pilotu" }),
    ).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("cs");
    expect(
      screen.getByRole("button", { name: "Souhlasím — zapnout Pilot" }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Nechat pozastaveno" }));
    expect(
      await screen.findByRole("heading", { level: 1, name: "Obecné" }),
    ).toBeInTheDocument();

    await waitFor(() => {
      const calls = saveSpy.mock.calls;
      const saved = calls[calls.length - 1]?.[0] as PilotConfig | undefined;
      expect(saved?.general.language).toBe("cs");
      expect(saved?.general.consent_given).toBe(true);
      expect(saved?.general.onboarding_completed).toBe(true);
    });
  });

  it("accepts consent, flushes the save first and then arms listening", async () => {
    const order: string[] = [];
    const saveSpy = vi.spyOn(backend, "saveConfig").mockImplementation(async (config) => {
      order.push("save");
      return mockBackend.saveConfig(config);
    });
    const listenSpy = vi.spyOn(backend, "setListening").mockImplementation(async (enabled) => {
      order.push(`listen:${String(enabled)}`);
      return mockBackend.setListening(enabled);
    });

    await showOnboarding();
    fireEvent.click(screen.getByRole("button", { name: "I agree — enable Pilot" }));

    expect(
      await screen.findByRole("heading", { level: 1, name: "General" }),
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(listenSpy).toHaveBeenCalledWith(true);
    });
    expect(order).toEqual(["save", "listen:true"]);

    const saved = saveSpy.mock.calls[0]?.[0] as PilotConfig;
    expect(saved.general.consent_given).toBe(true);
    expect(saved.general.onboarding_completed).toBe(true);
    expect(await backend.getConfig()).toMatchObject({
      general: { consent_given: true, onboarding_completed: true },
    });
    await waitFor(() => {
      expect(screen.getByTestId("status-pill")).toHaveAttribute("data-status", "listening");
    });
  });

  it("keeps Pilot paused when the user chooses Keep paused", async () => {
    const saveSpy = vi.spyOn(backend, "saveConfig");
    const listenSpy = vi.spyOn(backend, "setListening");

    await showOnboarding();
    fireEvent.click(screen.getByRole("button", { name: "Keep paused" }));

    expect(
      await screen.findByRole("heading", { level: 1, name: "General" }),
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(saveSpy).toHaveBeenCalledTimes(1);
    });
    const saved = saveSpy.mock.calls[0]?.[0] as PilotConfig;
    expect(saved.general.consent_given).toBe(true);
    expect(saved.general.onboarding_completed).toBe(true);
    expect(listenSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId("status-pill")).toHaveAttribute("data-status", "idle");
  });

  it("shows save errors inline and keeps the gate open until retry succeeds", async () => {
    const saveSpy = vi
      .spyOn(backend, "saveConfig")
      .mockRejectedValueOnce(new Error("Disk is full"));

    await showOnboarding();
    fireEvent.click(screen.getByRole("button", { name: "I agree — enable Pilot" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Couldn't save your choice.");
    expect(alert).toHaveTextContent("Disk is full");
    expect(
      screen.getByRole("heading", { level: 1, name: "Welcome to Pilot" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 1, name: "General" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "I agree — enable Pilot" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "I agree — enable Pilot" }));
    expect(
      await screen.findByRole("heading", { level: 1, name: "General" }),
    ).toBeInTheDocument();
    expect(saveSpy).toHaveBeenCalledTimes(2);
  });

  it("opens the README link from onboarding", async () => {
    const openUrlSpy = vi.spyOn(backend, "openUrl");
    await showOnboarding();

    fireEvent.click(screen.getByRole("link", { name: /Read the README/i }));
    await waitFor(() => {
      expect(openUrlSpy).toHaveBeenCalledWith(README_URL);
    });
  });

  it("does not show the gate when consent is already recorded", async () => {
    const config = createDefaultConfig();
    config.general.check_updates_on_start = false;
    config.general.consent_given = true;
    config.general.onboarding_completed = false;
    await mockBackend.saveConfig(config);

    render(<App />);
    expect(
      await screen.findByRole("heading", { level: 1, name: "General" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
