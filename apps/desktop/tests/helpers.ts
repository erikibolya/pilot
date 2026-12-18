/** Plain-function browser stubs shared by setup.ts and the test files. */

export const clipboardWrites: string[] = [];

export function resetClipboardWrites(): void {
  clipboardWrites.length = 0;
}

export function installMatchMediaStub(): void {
  if (typeof window === "undefined") return;
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
}

export function installClipboardStub(): void {
  if (typeof navigator === "undefined") return;
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: async (text: string) => {
        clipboardWrites.push(text);
      },
    },
  });
}
