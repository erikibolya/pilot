/**
 * English dictionary — source of truth for translation keys.
 * Every visible string in the Settings UI lives here or in cs.ts.
 */
export const en = {
  app: {
    name: "Pilot",
    beta: "BETA",
    settings: "Pilot Settings",
    version: "Version {version}",
  },
  nav: {
    preferences: "Preferences",
    system: "System",
    general: "General",
    voice: "Voice",
    brain: "Brain & Integrations",
    memory: "Memory & Knowledge",
    mcp: "MCP & Tools",
    autonomy: "Autonomy & Safety",
    appearance: "Appearance",
    debug: "Debug & Logs",
    about: "About & Diagnostics",
  },
  header: {
    general: {
      title: "General",
      subtitle: "Language, startup behaviour and updates.",
    },
    voice: {
      title: "Voice",
      subtitle: "Speech recognition engine, microphone and push-to-talk.",
    },
    brain: {
      title: "Brain & Integrations",
      subtitle: "Choose the model provider that plans and carries out your tasks.",
    },
    memory: {
      title: "Memory & Knowledge",
      subtitle: "Review what Pilot has learned about you, this computer and your apps.",
    },
    mcp: {
      title: "MCP & Tools",
      subtitle: "Connect coding agents to Pilot and review the exposed tools.",
    },
    autonomy: {
      title: "Autonomy & Safety",
      subtitle: "Decide what Pilot may do on its own and what always asks first.",
    },
    appearance: {
      title: "Appearance",
      subtitle: "Theme, accent colour and on-screen overlays.",
    },
    debug: {
      title: "Debug & Logs",
      subtitle: "Record what Pilot plans and does, then copy an annotated report.",
    },
    about: {
      title: "About & Diagnostics",
      subtitle: "Version, paths, diagnostics and updates.",
    },
  },
  save: {
    saving: "Saving…",
    saved: "Saved",
    error: "Couldn't save changes",
    retry: "Retry",
    loading: "Loading settings…",
    loadError: "Pilot couldn't load your settings.",
    loadErrorHint: "Check that the backend is running, then try again.",
    retryLoad: "Try again",
  },
  onboarding: {
    eyebrow: "First-run consent",
    title: "Welcome to Pilot",
    lead: "Before Pilot starts listening, here is exactly what it sends, where it goes and how you stay in control.",
    languageLabel: "Language",
    languageEn: "EN",
    languageCs: "Čeština",
    points: {
      data: {
        title: "What is sent when you speak or run a task",
        body: "Pilot sends the voice transcript and your request text — and, when Vision is on, a screenshot of the primary monitor — to the selected provider: local OpenCode on this computer, or the cloud provider you configure.",
      },
      cloud: {
        title: "Cloud only if you choose it",
        body: "Data reaches a cloud provider off this computer only if you select one (for example OpenAI, OpenRouter, DeepSeek or a cloud speech engine). Local OpenCode and local speech engines keep everything on this PC.",
      },
      keys: {
        title: "Keys stay in Windows",
        body: "API keys are stored in Windows Credential Manager and are never written to config.json.",
      },
      telemetry: {
        title: "No telemetry",
        body: "Pilot collects no telemetry — no analytics, usage statistics or crash reports.",
      },
      stop: {
        title: "You stay in control",
        body: "Press Esc twice (Esc Esc) to stop Pilot at any moment. Risky actions — sending, deleting, paying, closing apps and sign-in steps — are always confirmed first.",
      },
    },
    readme: "Read the README",
    readmeError: "Couldn't open the README.",
    accept: "I agree — enable Pilot",
    keepPaused: "Keep paused",
    keepPausedHint: "Pilot stays paused until you press Resume listening.",
    footnote:
      "You can change the provider, speech engine, autonomy and other options at any time in Settings.",
    error: "Couldn't save your choice.",
  },
  status: {
    title: "Pilot status",
    idle: "Idle",
    listening: "Listening",
    transcribing: "Transcribing",
    thinking: "Thinking",
    acting: "Acting",
    error: "Error",
    pauseListening: "Pause listening",
    resumeListening: "Resume listening",
    pausedHint: "Microphone is off",
    liveHint: "Microphone is live",
    toggleError: "Couldn't change the listening state.",
  },
  common: {
    add: "Add",
    remove: "Remove",
    copy: "Copy",
    copied: "Copied",
    optional: "Optional",
    recommended: "Recommended",
    default: "Default",
    enabled: "Enabled",
    disabled: "Disabled",
    on: "On",
    off: "Off",
  },
  general: {
    language: {
      title: "Language",
      description: "Language of the Pilot interface. Changes apply immediately.",
      en: "English",
      cs: "Čeština",
      enHint: "Interface in English",
      csHint: "Interface in Czech",
    },
    monitor: {
      title: "Monitor & multi-monitor",
      description: "Where Pilot looks and clicks when more than one monitor is connected.",
      active: "Follow active window",
      primary: "Always primary monitor",
      activeHint: "Pilot captures and controls the monitor that contains the active application. Works on any monitor without moving windows.",
      primaryHint: "Pilot always works on the primary monitor and moves the foreground window there before acting — apps opened on another monitor are brought back.",
    },
    startup: {
      title: "Startup & behaviour",
      description: "How Pilot starts and behaves when you close this window.",
    },
    startWithWindows: {
      title: "Start with Windows",
      description: "Launch Pilot in the tray when you sign in to Windows.",
    },
    closeToTray: {
      title: "Close window to tray",
      description: "Closing Settings keeps Pilot running quietly in the notification area.",
    },
    checkUpdatesOnStart: {
      title: "Check for updates on start",
      description: "Look for a newer version of Pilot when the app starts.",
    },
  },
  updates: {
    title: "Updates",
    description:
      "Pilot checks GitHub Releases, verifies the Ed25519-signed update manifest and checks the installer's SHA-256 before installing.",
    currentVersion: "Current version",
    check: "Check for updates",
    checking: "Checking for updates…",
    idle: "Run a check to see whether a newer version is available.",
    upToDate: {
      title: "You're up to date",
      description: "Pilot {latest} is the newest available version.",
      descriptionNoLatest: "No newer release was found on GitHub.",
    },
    available: {
      title: "Update available: Pilot {version}",
      description: "A newer version is ready to download and install.",
      releaseNotes: "Release notes",
      install: "Download & install",
      installing: "Downloading & installing…",
      installSuccess: "Update installer started. Pilot may close while updating — open it again from the tray afterwards.",
      installer: "Installer: {name}",
      viewRelease: "View release on GitHub",
    },
    installError: "The update couldn't be installed.",
    noReleases: {
      title: "No releases published yet",
      description: "There is no published Pilot release on GitHub yet. Check back later.",
    },
    error: {
      title: "Update check failed",
      description: "Pilot couldn't reach GitHub Releases. Check your connection and try again.",
    },
    github: "GitHub releases",
    checksum: "SHA-256 verified",
  },
  secrets: {
    configured: "Configured",
    notConfigured: "Not set",
    placeholder: "Paste API key…",
    storedNote: "Stored securely in Windows Credential Manager — never written to config.json.",
    save: "Save key",
    saving: "Saving…",
    replace: "Replace",
    remove: "Remove",
    cancel: "Cancel",
    saved: "Key saved",
    removed: "Key removed",
    saveError: "Couldn't save the key.",
    removeError: "Couldn't remove the key.",
    emptyError: "Enter a key before saving.",
    show: "Show key",
    hide: "Hide key",
    keys: {
      sttCloudHttp: "API key",
      sttCloudStream: "API key",
      brainOpenAi: "OpenAI API key",
      brainOpenRouter: "OpenRouter API key",
      brainDeepSeek: "DeepSeek API key",
      brainOpenAiCompatible: "API key (optional)",
    },
  },
  voice: {
    engine: {
      title: "Speech recognition engine",
      description: "Pick where your voice is transcribed. You can switch engines at any time.",
    },
    engines: {
      "local-gpu": {
        name: "Local GPU",
        description: "faster-whisper on your NVIDIA GPU — fast, private and free.",
      },
      "local-cpu": {
        name: "Local CPU",
        description: "faster-whisper on the CPU — works on any PC without a GPU.",
      },
      "native-onnx": {
        name: "Native ONNX",
        description: "Planned native ONNX runtime — not implemented yet; selecting it reports a clear error.",
      },
      "cloud-http": {
        name: "Cloud HTTP",
        description:
          "OpenAI-compatible /audio/transcriptions endpoint (Groq, OpenAI or a local server).",
      },
      "cloud-stream": {
        name: "Cloud streaming",
        description: "Deepgram WebSocket streaming — live partials while you speak and a final transcript when you stop.",
      },
      hybrid: {
        name: "Hybrid",
        description:
          "Local partial transcripts while you speak, then the final sentence through your cloud transcription endpoint (falls back to local if cloud is not configured).",
      },
    },
    settings: {
      title: "Engine settings",
      description: "Fine-tune the selected speech recognition engine.",
    },
    localModel: {
      label: "Local model",
      hint: "Small is fast (~460 MB). Medium and Large need more VRAM.",
      small: "Small — fastest (~460 MB)",
      medium: "Medium — balanced (~1.5 GB)",
      large: "Large v3 Turbo — most accurate (~1.6 GB)",
    },
    device: {
      label: "Device",
      hint: "Local GPU tries CUDA first and falls back to the CPU engine; local CPU never uses CUDA.",
      auto: "Auto",
      cuda: "CUDA (GPU)",
      cpu: "CPU",
    },
    language: {
      label: "Recognition language",
      hint: "Language the engine should expect.",
      cs: "Czech (cs)",
      en: "English (en)",
    },
    nativeNote:
      "The native ONNX engine is not implemented yet. Use local-gpu, local-cpu, cloud-http, cloud-stream or hybrid.",
    cloudHttp: {
      baseUrl: {
        label: "API base URL",
        placeholder: "https://api.groq.com/openai/v1",
        hint: "OpenAI-compatible endpoint that serves /audio/transcriptions.",
      },
      model: {
        label: "Transcription model",
        placeholder: "whisper-large-v3-turbo",
      },
    },
    cloudStream: {
      provider: {
        label: "Provider",
        deepgram: "Deepgram",
      },
      model: {
        label: "Streaming model",
        placeholder: "nova-3",
      },
      hint: "Streaming partials use a WebSocket connection. The API key is stored in Windows Credential Manager.",
    },
    hybrid: {
      finalEngine: {
        label: "Final transcription engine",
        hint: "Used for the accurate final transcript after you stop speaking.",
        cloudHttp: "Cloud HTTP",
        localGpu: "Local GPU (faster-whisper)",
        localCpu: "Local CPU (faster-whisper)",
      },
      streamLabel: "Streaming partials (cloud)",
    },
    test: {
      button: "Test speech recognition",
      stop: "Stop test",
      preparing: "Preparing engine…",
      listening: "Listening — speak now…",
      transcribing: "Transcribing…",
      doneTitle: "Recognized",
      errorTitle: "Test failed",
      cancelledTitle: "Test stopped",
      placeholder: "Start speaking — the live transcript appears here.",
      finalizing: "Finalizing transcript…",
      preparingHint: "Starting the speech engine and microphone…",
      hint: "Opens the microphone for one utterance and transcribes it directly with the selected engine. Nothing is sent to the brain and no actions are run; normal listening is paused during the test and restored afterwards.",
      stats: "Recording {record} s · Final transcript {latency} s",
      livePartials: "Live partials on",
      finalOnly: "Final transcript only",
      noSpeech: "No speech detected — check your microphone or lower the VAD threshold.",
      cancelBeforeSpeech: "Test stopped before any speech was detected.",
      cancelListeningChanged: "Test cancelled because listening was toggled.",
      cancelConsent: "Consent is required before testing speech recognition.",
      cancelled: "Test cancelled.",
    },
    activation: {
      title: "Activation & input",
      description: "Control how Pilot starts and stops listening.",
    },
    handsFree: {
      title: "Hands-free",
      description:
        "Keep the microphone open and detect speech automatically with voice activity detection.",
    },
    pushToTalk: {
      title: "Push-to-talk shortcut",
      description: "Press the shortcut to start and stop recording while hands-free is off.",
      placeholder: "f9",
      hint: "Click the field and press the keys, for example F9 or Ctrl+Space.",
      capturing: "Press keys…",
      clear: "Clear shortcut",
    },
    streamingPartials: {
      title: "Streaming partials",
      description: "Show words on screen while you are still speaking (streaming engines only).",
    },
    vad: {
      title: "VAD threshold",
      description: "How loud a sound must be to count as speech. Lower is more sensitive.",
      low: "Sensitive",
      medium: "Balanced",
      high: "Strict",
    },
    silence: {
      title: "End-of-speech silence",
      description: "How long Pilot waits in silence before it finishes your sentence.",
      value: "{value} ms",
    },
    microphone: {
      title: "Microphone",
      description: "Input device used for voice commands.",
      label: "Input device",
      default: "Default microphone",
      systemDefault: "System default device",
      fallback: "The device list is unavailable — using the default microphone.",
      loading: "Looking for microphones…",
    },
  },
  brain: {
    privacy: {
      title: "What leaves this computer",
      body: "When you speak or run a task, Pilot sends your request text, voice transcript and (when Vision is on) a screenshot of the primary monitor to the selected provider: local OpenCode on this computer, or the cloud provider you configured. API keys stay in Windows Credential Manager and are never written to config.json. There is no telemetry.",
    },
    provider: {
      title: "Model provider",
      description:
        "The brain turns your request into a step-by-step plan. Pick a provider and a model.",
      label: "Provider",
    },
    model: {
      label: "Model",
      hint: "Use the provider/model form shown in the examples below.",
    },
    spec: {
      label: "Saved provider string",
    },
    examples: {
      label: "Examples",
      opencode: "opencode:deepseek/deepseek-flash",
      openaiCompatible: "openai-compatible:qwen2.5:7b",
      ollama: "ollama:qwen3:8b",
      openrouter: "openrouter:anthropic/claude-sonnet-4",
      deepseek: "deepseek:deepseek-chat",
      openai: "openai:gpt-4o-mini",
      auto: "auto",
      fake: "fake:demo",
    },
    providers: {
      auto: {
        name: "Auto",
        description:
          "Use OpenCode when it is running, otherwise fall back to the offline demo planner.",
      },
      opencode: {
        name: "OpenCode",
        description: "Local OpenCode service with your configured models.",
      },
      "openai-compatible": {
        name: "OpenAI-compatible",
        description:
          "Any OpenAI-compatible /chat/completions endpoint such as LM Studio or vLLM.",
      },
      ollama: {
        name: "Ollama",
        description: "Local models served by Ollama on port 11434.",
      },
      openrouter: {
        name: "OpenRouter",
        description: "Hosted models from many vendors through a single API.",
      },
      deepseek: {
        name: "DeepSeek",
        description: "DeepSeek hosted chat models.",
      },
      openai: {
        name: "OpenAI",
        description: "OpenAI hosted models.",
      },
      "fake:demo": {
        name: "Demo (offline)",
        description: "No model calls — returns a fixed demo plan. Great for trying Pilot safely.",
      },
    },
    modelPlaceholder: {
      opencode: "deepseek/deepseek-flash",
      "openai-compatible": "qwen2.5:7b",
      ollama: "qwen3:8b",
      openrouter: "anthropic/claude-sonnet-4",
      deepseek: "deepseek-chat",
      openai: "gpt-4o-mini",
    },
    opencode: {
      section: "OpenCode connection",
      urlLabel: "OpenCode URL",
      urlPlaceholder: "http://127.0.0.1:28894",
      urlHint: "Address of the local OpenCode service.",
      passwordFileLabel: "OpenCode service.json path",
      passwordFilePlaceholder: "%USERPROFILE%\\.config\\opencode\\service.json",
      passwordFileHint:
        "JSON file with the OpenCode password ({\"password\": \"…\"}). Leave empty to use the default %USERPROFILE%\\.config\\opencode\\service.json.",
      autoNote:
        "Used when OpenCode is detected. If it isn't running, Pilot falls back to the offline demo planner.",
    },
    openaiCompatible: {
      baseUrlLabel: "OpenAI-compatible base URL",
      baseUrlPlaceholder: "http://127.0.0.1:1234/v1",
      baseUrlHint:
        "Base URL of the OpenAI-compatible endpoint, for example LM Studio or vLLM. Leave empty to fall back to the PILOT_OPENAI_BASE_URL environment variable.",
    },
    ollama: {
      baseUrlLabel: "Ollama URL",
      baseUrlPlaceholder: "http://127.0.0.1:11434/v1",
      baseUrlHint:
        "URL of the Ollama server. Leave empty to fall back to OLLAMA_BASE_URL or the default http://127.0.0.1:11434/v1.",
    },
    compatNote:
      "The base URL from the Settings field above is used when set; when it is empty, Pilot falls back to the PILOT_OPENAI_BASE_URL environment variable. The API key is loaded from the secure store.",
    ollamaNote:
      "The Ollama URL from the Settings field above is used when set; when it is empty, Pilot falls back to OLLAMA_BASE_URL and then http://127.0.0.1:11434/v1.",
    fakeNote: "No network or API key is needed. Pilot replies with a deterministic demo plan.",
    autoNote: "Uses local OpenCode when running; otherwise falls back to the offline fake:demo planner (dry-run only on a real desktop).",
    keyNote: "The key is stored in Windows Credential Manager and never written to config.json.",
    behaviour: {
      title: "Behaviour",
      description: "Language, screen awareness and confirmation timing.",
    },
    language: {
      label: "Assistant language",
      hint: "Language Pilot uses for plans and replies.",
      cs: "Czech",
      en: "English",
    },
    vision: {
      title: "Vision & screenshots",
      description: "Attach a screenshot of the active screen to each task so Pilot can see what you see.",
    },
    confirmTimeout: {
      label: "Confirmation timeout",
      description: "How long Pilot waits for approval of a risky step before treating it as declined.",
      value: "{value} s",
    },
    fastModel: {
      label: "Fast model",
      description: "Reserved for future fast routing (stored only; not used yet).",
      placeholder: "e.g. deepseek/deepseek-flash",
    },
    test: {
      button: "Test connection",
      testing: "Testing…",
      successTitle: "Connection check passed",
      errorTitle: "Connection check failed",
      hint: "Runs the provider preflight check without sending a task.",
    },
  },
  mcp: {
    requiredNote:
      "The tray app runs an authenticated local HTTP MCP server at http://127.0.0.1:<port>/mcp when the server is enabled and an access token is saved (POST JSON-RPC 2.0 with Authorization: Bearer <token>). The stdio bridge still works with pilot serve + pilot mcp.",
    server: {
      title: "MCP server",
      description:
        "Expose Pilot tasks to coding agents such as Claude Code, Codex and Cursor over the tray app's local HTTP endpoint or the stdio bridge.",
    },
    enabled: {
      title: "Enable MCP server",
      description:
        "Allow local MCP clients to start and inspect Pilot tasks. When enabled and a token is saved, the tray app starts the local HTTP MCP server automatically.",
    },
    endpoint: {
      label: "Local endpoint",
      note: "POST JSON-RPC 2.0 · header Authorization: Bearer <token>",
    },
    port: {
      title: "Server port",
      description: "Local port for the tray app's HTTP MCP server (1024–65535).",
      invalid: "Enter a port between 1024 and 65535.",
    },
    allowDrive: {
      title: "Allow drive mode",
      description: "Let agents control the mouse and keyboard. Risky confirmations are still declined in MCP mode.",
      warning: "Drive mode gives connected agents real control over your computer. Only enable it for agents you trust.",
    },
    token: {
      title: "Access token",
      description:
        "Bearer token required by every request to the local HTTP MCP server (Authorization: Bearer <token>). Stored in Windows Credential Manager.",
      configured: "Token configured",
      notConfigured: "No token yet",
      generate: "Generate token",
      regenerate: "Regenerate",
      copy: "Copy token",
      copied: "Copied",
      remove: "Remove token",
      revealNote: "Copy this token now. For your security it is only shown once and cannot be displayed again.",
      generateError: "Couldn't generate the token.",
      copyError: "Couldn't copy the token.",
      removeError: "Couldn't remove the token.",
    },
    snippets: {
      title: "Connect an agent",
      description:
        "Pick your agent and connection method, then paste the snippet into its configuration.",
      tabsLabel: "Agent configuration",
      transportLabel: "Connection method",
      transportStdio: "Stdio",
      transportHttp: "HTTP",
      claude: "Claude Code",
      codex: "Codex",
      cursor: "Cursor",
      claudeHint: "Run this command in a terminal:",
      claudeHttpHint: "Run this command in a terminal — the tray app serves the HTTP endpoint:",
      codexHint: "Add to ~/.codex/config.toml:",
      codexHttpHint: "Add this HTTP server entry to your Codex MCP configuration (JSON):",
      cursorHint: "Add to .cursor/mcp.json (or ~/.cursor/mcp.json):",
      cursorHttpHint: "Add this HTTP server entry to .cursor/mcp.json (or ~/.cursor/mcp.json):",
      copy: "Copy snippet",
      copied: "Copied",
      copyError: "Couldn't copy to the clipboard.",
      drive: "Add \"--allow-drive\" to the args only if you enabled drive mode above.",
      driveHttp: "The HTTP server uses the \"Allow drive mode\" switch above automatically.",
      requiresBrain: "The stdio bridge requires a running Pilot brain (pilot serve).",
      requiresTray:
        "Requires the tray app running with \"Enable MCP server\" on and an access token saved — the tray app starts the local HTTP server automatically.",
      tokenPlaceholderNote:
        "The snippet uses <token> as a placeholder. Generate an access token above and replace <token> with it, or generate a new token to see it substituted here.",
    },
    tools: {
      title: "Available tools",
      description: "Every connected agent can call these MCP tools.",
      note: "Risky steps are never confirmed automatically in MCP mode — they are declined. Drive mode is only available when explicitly allowed above.",
      names: {
        pilot_run_task: "Start a natural-language task and return its task id.",
        pilot_task_status: "Check the status and result of a running or finished task.",
        pilot_tasks: "List recent tasks with their state and summary.",
        pilot_stop: "Stop the task that is currently running.",
        pilot_health: "Check whether the Pilot brain is reachable and ready.",
      },
    },
  },
  autonomy: {
    level: {
      title: "Autonomy level",
      description: "Choose how much Pilot may do without asking. Every action still passes the safety gate.",
      current: "Current level: {level} · {name}",
      recommended: "Recommended default",
      badge: "Level {level}",
      runs: "Without asking",
      confirms: "Still confirms",
      groupsLabel: "Autonomy level",
    },
    levels: {
      "0": {
        name: "Prepare",
        description: "Pilot only plans and shows what it would do. Nothing on your computer changes.",
        runs: "Planning and previews only",
        confirms: "Nothing is executed",
      },
      "1": {
        name: "Confirm everything",
        description: "Pilot may read the screen and plan. Every click, keystroke and scroll waits for your approval.",
        runs: "Reading the screen and planning",
        confirms: "Every action line (click, type, scroll, …)",
      },
      "2": {
        name: "Cautious",
        description: "Common clicks, scrolling and typing into ordinary fields run without asking. Sending, deleting, paying, closing apps and sign-in steps are confirmed.",
        runs: "Clicks, scrolling and typing in ordinary fields",
        confirms: "Sending, deleting, paying, closing apps, sign-in",
      },
      "3": {
        name: "Independent",
        description: "Pilot also handles ordinary navigation and typing on its own. Sending, deleting, paying, closing apps and system changes stay confirmed unless you opt in below.",
        runs: "Common navigation, forms and typing",
        confirms: "Deleting, paying, closing apps, system changes",
      },
      "4": {
        name: "Full autonomy",
        description: "Everything runs without asking, including sending and deleting. Payments, passwords and other hard limits stay off unless you enable them below.",
        runs: "Sending, deleting and everything else",
        confirms: "Only the limits you switch on below",
      },
    },
    safety: {
      title: "Safety switches",
      description: "Extra permissions that only become available at higher autonomy levels.",
    },
    passwords: {
      title: "Type into password fields",
      description: "Pilot may type characters you dictate into password fields. It never reads, stores or sends your passwords.",
      locked: "Available from level 3 (Independent).",
      warning: "Pilot can now type into password fields. Your passwords are still never read, stored or sent to a model.",
    },
    send: {
      title: "Send without confirmation",
      description: "Submit forms, send messages and press Enter without asking first.",
      locked: "Available from level 3 (Independent).",
      always: "Always on at level 4 (Full autonomy).",
      active: "Active — Pilot may send and submit without asking.",
      inactive: "Inactive — every send and submit is confirmed.",
    },
    terminal: {
      title: "Allow terminal & scripts",
      description: "Let Pilot open cmd/PowerShell and run scripts without asking. Use it when it needs to look up information from local git config or similar tools.",
      locked: "Available only at level 4 (Full autonomy).",
      warning: "Pilot can open a command line and run any command or script on this computer without asking. That can change or delete files and settings — enable it only if you trust it.",
    },
    payments: {
      title: "Allow payments",
      description: "Let Pilot complete purchases and payment flows without asking.",
      locked: "Available only at level 4 (Full autonomy).",
      warning: "Pilot can complete purchases and payments without asking. Money can leave your account — this cannot be undone.",
    },
    notes: {
      title: "Per-app notes",
      description: "Tell Pilot how to behave in a specific app. Notes are passed to the planner when that app is in focus.",
      appLabel: "App name",
      appPlaceholder: "e.g. Microsoft Outlook",
      noteLabel: "Note",
      notePlaceholder: "e.g. Never send emails to external domains without asking",
      add: "Add note",
      remove: "Remove note for {app}",
      empty: "No per-app notes yet. Add one above to guide Pilot in a specific app.",
      invalid: "Enter both an app name and a note.",
      replaces: "Saving an existing app name updates its note.",
    },
    audit: {
      title: "Recent actions",
      description: "A record of actions Pilot performed on its own appears here.",
      empty: "No recent actions",
      emptyHint: "When Pilot acts on its own, the audit trail shows what it did and when.",
      loadError: "Couldn't load the audit log.",
      refresh: "Refresh",
    },
    reset: {
      title: "Reset autonomy",
      description: "Restores level 2 (Cautious), turns off optional permissions and clears per-app notes.",
      button: "Reset to defaults",
      done: "Autonomy settings were reset to defaults.",
    },
  },
  appearance: {
    theme: {
      title: "Theme",
      description: "Choose how Pilot looks. System follows your Windows theme.",
      dark: "Dark",
      light: "Light",
      system: "System",
      darkHint: "Deep neutral surfaces",
      lightHint: "Bright, calm surfaces",
      systemHint: "Match Windows",
    },
    accent: {
      title: "Accent colour",
      description: "Used for highlights, focus rings and the on-screen listening overlays.",
    },
    accents: {
      amber: "Amber",
      indigo: "Indigo",
      cyan: "Cyan",
      violet: "Violet",
    },
    overlays: {
      title: "On-screen overlays",
      description: "How Pilot appears while it listens and acts on your computer.",
      hint: "Open the on-screen editor to place and style the real overlays directly on your desktop.",
    },
    listeningAnimation: {
      title: "Listening animation",
      description: "Show the animated pill with live transcript while Pilot listens.",
    },
    controlFrame: {
      title: "Control frame",
      description: "Draw a soft glow around every monitor while Pilot is controlling the computer.",
    },
    controlFrameOpacity: {
      title: "Control frame opacity",
      description: "How strongly the glow is visible.",
      value: "{value}%",
    },
    editor: {
      open: "Configure overlays on screen",
      close: "Done — close editor",
      done: "Done",
      title: "Overlay editor",
      description: "Select an element below to fine-tune it, or drag it directly on the desktop.",
      notice:
        "The overlays are visible on your real screen while the editor is open. Drag them directly on the desktop or fine-tune them here. Normal listening is paused while editing, and dragging works across monitors with the mouse.",
      errorTitle: "Overlay editor isn't available",
      tabsLabel: "Overlay element",
      tabs: {
        chip: "Chip",
        listening: "Listening pill",
        confirm: "Confirm bar",
        frame: "Control frame",
      },
      x: "Horizontal position",
      y: "Vertical position",
      scale: "Size",
      opacity: "Opacity",
      thickness: "Border thickness",
      confirmColorNote: "Risk colours are fixed for confirmations.",
      accent: "Accent colour",
      customColor: "Custom accent colour",
      themeDefault: "Theme default",
      colors: {
        amber: "Amber",
        indigo: "Indigo",
        cyan: "Cyan",
        violet: "Violet",
        green: "Green",
        red: "Red",
      },
      resetChip: "Reset chip to defaults",
      resetListening: "Reset listening pill to defaults",
      resetConfirm: "Reset confirm bar to defaults",
      resetFrame: "Reset control frame to defaults",
      values: {
        percent: "{value} %",
      },
    },
  },
  debug: {
    tracing: {
      title: "Debug tracing",
      description: "Capture detailed traces of what Pilot plans and does so action problems can be diagnosed.",
      enabled: {
        title: "Enable task tracing",
        description: "Record each voice task: transcript, planner prompt and raw output, commands, results, UI elements and errors.",
      },
      screenshots: {
        title: "Save screenshots",
        description: "Store the JPEG frames sent to the vision model in the trace folder.",
      },
      keep: {
        title: "Traces to keep",
        description: "Older trace folders are removed automatically.",
        value: "{value} traces",
      },
      privacyTitle: "Traces may contain sensitive content",
      privacy: "A trace includes what you said or typed, screen contents and screenshots of the primary monitor. Enable tracing only while reproducing a problem and share reports only with people you trust. Nothing is recorded while tracing is off.",
    },
    traces: {
      title: "Recorded traces",
      description: "Reproduce the problem, then come back here, pick the trace and copy its report.",
      refresh: "Refresh",
      openFolder: "Open traces folder",
      folderOpened: "Opened {path}",
      empty: "No traces yet. Enable task tracing, reproduce the problem (for example ask Pilot to open Gmail and the first email), then return here.",
      loadError: "Couldn't load traces.",
      noneSelected: "Select a trace to build a report.",
      outcome: "Outcome",
      events: "Events",
      screenshots: "Screenshots",
      instructionEmpty: "(no request captured)",
      note: {
        label: "What went wrong? (included in the report)",
        placeholder: "Example: Pilot opened Gmail in Chrome, but did not click the first email and still said it did.",
      },
      reportTitle: "Debug report",
      build: "Build report",
      building: "Building report…",
      copy: "Copy report",
      copied: "Report copied",
      copyError: "Couldn't copy the report.",
      reportError: "Couldn't build the report.",
      emptyReport: "No report yet. Select a trace and build the report.",
    },
  },
  memory: {
    about: {
      title: "How Pilot remembers",
      description: "Pilot keeps durable notes across tasks and restarts so it does not have to rediscover how your apps and computer work.",
      notice:
        "Pilot can save facts itself with the remember command and delete them with forget. Entries are stored locally in knowledge.json and included in every task prompt. Do not store passwords, PINs or payment details here — Pilot is instructed never to save secrets, but you can remove anything at any time.",
    },
    entries: {
      title: "Saved knowledge",
      description: "Facts and app workflows Pilot can reuse in future tasks.",
      count: "{count} entries",
      refresh: "Refresh",
      clearAll: "Clear all",
      loading: "Loading knowledge…",
      loadError: "Couldn't load knowledge",
      empty: "Nothing saved yet. Pilot adds entries automatically when it learns something useful (or you can add one below).",
      noTopic: "general",
      remove: "Forget entry #{id}",
    },
    form: {
      title: "Add knowledge manually",
      description: "Teach Pilot a durable fact or a workflow hint, for example which browser tab to use for Messenger.",
      topicLabel: "Topic (optional)",
      topicPlaceholder: "e.g. Messenger",
      textLabel: "Knowledge",
      textPlaceholder: "e.g. Use the existing facebook.com/messages tab; messenger.com asks for a PIN.",
      add: "Remember",
      invalid: "Enter the knowledge text first.",
    },
  },
  about: {
    hero: {
      description: "A voice-first desktop copilot for Windows. Speak naturally and Pilot plans and carries out the steps with your permission.",
      build: "Desktop shell · Tauri 2 · React 19",
    },
    paths: {
      title: "Application",
      description: "Where Pilot keeps its files and which platform it runs on.",
      version: "Version",
      configPath: "Config file",
      dataDir: "Data directory",
      platform: "Platform",
      openConfigFolder: "Open config folder",
      openReadme: "Open README",
      openError: "Couldn't complete that action.",
    },
    diagnostics: {
      title: "Diagnostics",
      description: "A quick doctor-style summary of your Pilot installation.",
      run: "Run diagnostics",
      running: "Running diagnostics…",
      error: "Diagnostics couldn't be completed.",
      empty: "No diagnostics output was returned.",
    },
    links: {
      title: "Links & updates",
      description: "Release notes, documentation and update checks.",
      github: "GitHub releases",
      readme: "README",
      linksLabel: "Project links",
    },
  },
} as const;

type Widen<T> = {
  [K in keyof T]: T[K] extends string ? string : Widen<T[K]>;
};

/** Shape of a complete dictionary (values widened to string). */
export type Dictionary = Widen<typeof en>;
