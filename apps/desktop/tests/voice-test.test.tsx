import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { backend, mockBackend } from "../src/lib/backend";
import { createDefaultConfig } from "../src/lib/defaults";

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

describe("Voice page live speech-recognition test", () => {
  it("shows the hint and upgrades to a live panel while testing", async () => {
    await renderOnboarded();
    navigate("Voice");

    expect(
      screen.getByText(/Opens the microphone for one utterance and transcribes it directly/),
    ).toBeInTheDocument();
    expect(screen.queryByTestId("stt-test-panel")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));

    expect(await screen.findByText("Listening — speak now…")).toBeInTheDocument();
    expect(screen.getByTestId("stt-test-panel")).toHaveAttribute("data-state", "listening");
    expect(screen.getByText("Start speaking — the live transcript appears here.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop test" })).toBeEnabled();

    act(() => {
      mockBackend.emitSttTest({ partial: "dobrý den", elapsed_ms: 1500 });
    });
    expect(screen.getByTestId("stt-test-partial")).toHaveTextContent("dobrý den");
    expect(screen.getByTestId("stt-test-timer")).toHaveTextContent("1.5 s");
  });

  it("shows the final transcript with recording and latency stats", async () => {
    await renderOnboarded();
    navigate("Voice");

    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));
    await screen.findByText("Listening — speak now…");

    act(() => {
      mockBackend.emitSttTest({
        state: "transcribing",
        active: true,
        partial: "dnešní schůzka",
        record_ms: 2400,
      });
    });
    await waitFor(() =>
      expect(screen.getByTestId("stt-test-panel")).toHaveAttribute("data-state", "transcribing"),
    );
    expect(screen.getByRole("button", { name: "Transcribing…" })).toBeDisabled();
    expect(screen.getByText("Finalizing transcript…")).toBeInTheDocument();

    act(() => {
      mockBackend.emitSttTest({
        state: "done",
        active: false,
        final_text: "Dnešní schůzka je v pět.",
        partial: "Dnešní schůzka je v pět.",
        record_ms: 2400,
        latency_ms: 380,
        elapsed_ms: 3200,
      });
    });

    expect(await screen.findByTestId("stt-test-final")).toHaveTextContent(
      "Dnešní schůzka je v pět.",
    );
    expect(screen.getByTestId("stt-test-stats")).toHaveTextContent(
      "Recording 2.4 s · Final transcript 0.38 s",
    );
    expect(screen.getByText("Recognized")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test speech recognition" })).toBeEnabled();
  });

  it("calls stop_stt_test from the Stop test button", async () => {
    const stopSpy = vi.spyOn(backend, "stopSttTest");
    await renderOnboarded();
    navigate("Voice");

    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));
    await screen.findByText("Listening — speak now…");

    fireEvent.click(screen.getByRole("button", { name: "Stop test" }));

    await waitFor(() => expect(stopSpy).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("Test stopped")).toBeInTheDocument();
    expect(screen.getByTestId("stt-test-message")).toHaveTextContent(
      "Test stopped before any speech was detected.",
    );
    expect(screen.getByRole("button", { name: "Test speech recognition" })).toBeEnabled();
  });

  it("flushes a pending engine change before starting the test", async () => {
    const order: string[] = [];
    const saveSpy = vi.spyOn(backend, "saveConfig").mockImplementation(async (config) => {
      order.push(`save:${config.voice.engine}`);
      return mockBackend.saveConfig(config);
    });
    const startSpy = vi.spyOn(backend, "startSttTest").mockImplementation(async () => {
      order.push("start");
      return mockBackend.startSttTest();
    });

    await renderOnboarded();
    navigate("Voice");

    // Change the engine and immediately click Test before the 200 ms debounce.
    fireEvent.click(screen.getByRole("radio", { name: /Cloud HTTP/ }));
    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));

    await screen.findByText("Listening — speak now…");
    await waitFor(() => expect(startSpy).toHaveBeenCalledTimes(1));
    expect(order).toEqual(["save:cloud-http", "start"]);
    expect(saveSpy).toHaveBeenCalledTimes(1);
    expect((await mockBackend.getConfig()).voice.engine).toBe("cloud-http");
  });

  it("stops an active test when leaving the Voice page", async () => {
    const stopSpy = vi.spyOn(backend, "stopSttTest");
    await renderOnboarded();
    navigate("Voice");

    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));
    await screen.findByText("Listening — speak now…");

    navigate("General");

    expect(await screen.findByRole("heading", { level: 1, name: "General" })).toBeInTheDocument();
    await waitFor(() => expect(stopSpy).toHaveBeenCalledTimes(1));
    expect((await mockBackend.getSttTest()).active).toBe(false);
  });

  it("shows an error inline when the test cannot start", async () => {
    vi.spyOn(backend, "startSttTest").mockRejectedValueOnce(
      new Error("Consent is required before testing speech recognition."),
    );
    await renderOnboarded();
    navigate("Voice");

    fireEvent.click(screen.getByRole("button", { name: "Test speech recognition" }));

    expect(await screen.findByText("Test failed")).toBeInTheDocument();
    expect(screen.getByTestId("stt-test-message")).toHaveTextContent(
      "Consent is required before testing speech recognition.",
    );
    expect(screen.getByRole("button", { name: "Test speech recognition" })).toBeEnabled();
  });

  it("renders the live test in Czech", async () => {
    await renderOnboarded();
    fireEvent.click(screen.getByRole("radio", { name: /Čeština/ }));
    navigate("Hlas");

    fireEvent.click(screen.getByRole("button", { name: "Otestovat rozpoznávání řeči" }));
    expect(await screen.findByText("Poslouchám — mluvte…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Zastavit test" })).toBeInTheDocument();
    expect(screen.getByText("Začněte mluvit — průběžný přepis se zobrazí zde.")).toBeInTheDocument();
  });
});
