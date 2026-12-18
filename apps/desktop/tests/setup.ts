import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, vi } from "vitest";
import { mockBackend, setBackendForTests } from "../src/lib/backend";
import {
  installClipboardStub,
  installMatchMediaStub,
  resetClipboardWrites,
} from "./helpers";

if (typeof window !== "undefined") {
  if (!("ResizeObserver" in window)) {
    class ResizeObserverStub {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    Object.defineProperty(window, "ResizeObserver", {
      writable: true,
      configurable: true,
      value: ResizeObserverStub,
    });
  }
  if (typeof Element.prototype.scrollIntoView !== "function") {
    Element.prototype.scrollIntoView = vi.fn();
  }
  if (!HTMLElement.prototype.hasPointerCapture) {
    HTMLElement.prototype.hasPointerCapture = () => false;
  }
  if (!HTMLElement.prototype.setPointerCapture) {
    HTMLElement.prototype.setPointerCapture = () => undefined;
  }
  if (!HTMLElement.prototype.releasePointerCapture) {
    HTMLElement.prototype.releasePointerCapture = () => undefined;
  }
  installMatchMediaStub();
  installClipboardStub();
}

afterEach(() => {
  cleanup();
  resetClipboardWrites();
  setBackendForTests(null);
  mockBackend.reset();
  if (typeof document !== "undefined") {
    const root = document.documentElement;
    for (const attribute of [
      "data-theme",
      "data-theme-preference",
      "data-accent",
      "lang",
      "style",
    ]) {
      root.removeAttribute(attribute);
    }
    document.title = "Pilot Settings";
    document.body.innerHTML = "";
  }
});
