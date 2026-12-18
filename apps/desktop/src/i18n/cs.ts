import type { Dictionary } from "./en";

/** Czech dictionary — must mirror every key in en.ts. */
export const cs: Dictionary = {
  app: {
    name: "Pilot",
    beta: "BETA",
    settings: "Nastavení Pilotu",
    version: "Verze {version}",
  },
  nav: {
    preferences: "Předvolby",
    system: "Systém",
    general: "Obecné",
    voice: "Hlas",
    brain: "Mozek a integrace",
    mcp: "MCP a nástroje",
    autonomy: "Autonomie a bezpečnost",
    appearance: "Vzhled",
    about: "O aplikaci a diagnostika",
  },
  header: {
    general: {
      title: "Obecné",
      subtitle: "Jazyk, spouštění a aktualizace.",
    },
    voice: {
      title: "Hlas",
      subtitle: "Rozpoznávání řeči, mikrofon a push-to-talk.",
    },
    brain: {
      title: "Mozek a integrace",
      subtitle: "Vyberte poskytovatele modelu, který plánuje a provádí vaše úkoly.",
    },
    mcp: {
      title: "MCP a nástroje",
      subtitle: "Připojte programovací agenty k Pilotu a projděte dostupné nástroje.",
    },
    autonomy: {
      title: "Autonomie a bezpečnost",
      subtitle: "Určete, co smí Pilot udělat sám a co se vždy nejdřív zeptá.",
    },
    appearance: {
      title: "Vzhled",
      subtitle: "Motiv, barva akcentu a overlaye na obrazovce.",
    },
    about: {
      title: "O aplikaci a diagnostika",
      subtitle: "Verze, cesty, diagnostika a aktualizace.",
    },
  },
  save: {
    saving: "Ukládám…",
    saved: "Uloženo",
    error: "Změny se nepodařilo uložit",
    retry: "Zkusit znovu",
    loading: "Načítám nastavení…",
    loadError: "Pilot nemohl načíst vaše nastavení.",
    loadErrorHint: "Zkontrolujte, že backend běží, a zkuste to znovu.",
    retryLoad: "Zkusit znovu",
  },
  onboarding: {
    eyebrow: "Souhlas při prvním spuštění",
    title: "Vítejte v Pilotu",
    lead: "Než Pilot začne poslouchat, tady je přesně to, co odesílá, kam to jde a jak zůstáváte pod kontrolou.",
    languageLabel: "Jazyk",
    languageEn: "EN",
    languageCs: "Čeština",
    points: {
      data: {
        title: "Co se odesílá, když mluvíte nebo spustíte úkol",
        body: "Pilot odešle přepis hlasu a text požadavku — a při zapnuté Vision také snímek primárního monitoru — zvolenému poskytovateli: lokálnímu OpenCode na tomto počítači, nebo cloudovému poskytovateli, kterého nastavíte.",
      },
      cloud: {
        title: "Cloud jen když ho zvolíte",
        body: "Data se ke cloudovému poskytovateli mimo tento počítač dostanou jen tehdy, když nějakého zvolíte (například OpenAI, OpenRouter, DeepSeek nebo cloudový přepis řeči). Lokální OpenCode a lokální přepis řeči nechávají vše na tomto počítači.",
      },
      keys: {
        title: "Klíče zůstávají ve Windows",
        body: "API klíče jsou uloženy ve Správci přihlašovacích údajů Windows a nikdy se nezapisují do config.json.",
      },
      telemetry: {
        title: "Žádná telemetrie",
        body: "Pilot nesbírá žádnou telemetrii — analytiku, statistiky používání ani hlášení o pádech.",
      },
      stop: {
        title: "Vy zůstáváte pod kontrolou",
        body: "Pilot kdykoli zastavíte dvojím stiskem Esc (Esc Esc). Rizikové akce — odesílání, mazání, platby, zavírání aplikací a přihlašování — se vždy nejdřív potvrzují.",
      },
    },
    readme: "Přečíst README",
    readmeError: "Nepodařilo se otevřít README.",
    accept: "Souhlasím — zapnout Pilot",
    keepPaused: "Nechat pozastaveno",
    keepPausedHint: "Pilot zůstane pozastavený, dokud nestisknete Obnovit poslech.",
    footnote:
      "Poskytovatele, přepis řeči, autonomii a další možnosti můžete kdykoli změnit v Nastavení.",
    error: "Volbu se nepodařilo uložit.",
  },
  status: {
    title: "Stav Pilotu",
    idle: "Připraven",
    listening: "Poslouchá",
    transcribing: "Přepisuje",
    thinking: "Přemýšlí",
    acting: "Jedná",
    error: "Chyba",
    pauseListening: "Pozastavit poslech",
    resumeListening: "Obnovit poslech",
    pausedHint: "Mikrofon je vypnutý",
    liveHint: "Mikrofon je aktivní",
    toggleError: "Stav poslechu se nepodařilo změnit.",
  },
  common: {
    add: "Přidat",
    remove: "Odebrat",
    copy: "Kopírovat",
    copied: "Zkopírováno",
    optional: "Volitelné",
    recommended: "Doporučeno",
    default: "Výchozí",
    enabled: "Zapnuto",
    disabled: "Vypnuto",
    on: "Zapnuto",
    off: "Vypnuto",
  },
  general: {
    language: {
      title: "Jazyk",
      description: "Jazyk rozhraní Pilotu. Změna se projeví okamžitě.",
      en: "English",
      cs: "Čeština",
      enHint: "Rozhraní v angličtině",
      csHint: "Rozhraní v češtině",
    },
    startup: {
      title: "Spouštění a chování",
      description: "Jak se Pilot spouští a co udělá po zavření tohoto okna.",
    },
    startWithWindows: {
      title: "Spustit s Windows",
      description: "Po přihlášení do Windows spustí Pilot na liště oznámení.",
    },
    closeToTray: {
      title: "Zavřením okna minimalizovat do lišty",
      description: "Zavřením nastavení necháte Pilot běžet dál tiše v oznamovací oblasti.",
    },
    checkUpdatesOnStart: {
      title: "Kontrolovat aktualizace při spuštění",
      description: "Při startu aplikace zjistí, zda je k dispozici novější verze Pilotu.",
    },
  },
  updates: {
    title: "Aktualizace",
    description:
      "Pilot kontroluje GitHub Releases a před instalací ověří SHA-256 kontrolní součet každého instalátoru.",
    currentVersion: "Aktuální verze",
    check: "Zkontrolovat aktualizace",
    checking: "Kontroluji aktualizace…",
    idle: "Spusťte kontrolu a zjistěte, zda je dostupná novější verze.",
    upToDate: {
      title: "Máte nejnovější verzi",
      description: "Pilot {latest} je nejnovější dostupná verze.",
      descriptionNoLatest: "Na GitHubu nebylo nalezeno novější vydání.",
    },
    available: {
      title: "Dostupná aktualizace: Pilot {version}",
      description: "Novější verze je připravena ke stažení a instalaci.",
      releaseNotes: "Poznámky k vydání",
      install: "Stáhnout a nainstalovat",
      installing: "Stahuji a instaluji…",
      installSuccess: "Instalace aktualizace spuštěna. Pilot se může během aktualizace zavřít — po dokončení ho znovu otevři z tray.",
      installer: "Instalátor: {name}",
      viewRelease: "Zobrazit vydání na GitHubu",
    },
    installError: "Aktualizaci se nepodařilo nainstalovat.",
    noReleases: {
      title: "Zatím žádná vydání",
      description: "Na GitHubu zatím není publikované žádné vydání Pilotu. Zkuste to později.",
    },
    error: {
      title: "Kontrola aktualizací selhala",
      description: "Pilot se nedostal na GitHub Releases. Zkontrolujte připojení a zkuste to znovu.",
    },
    github: "Vydání na GitHubu",
    checksum: "SHA-256 ověřeno",
  },
  secrets: {
    configured: "Nastaveno",
    notConfigured: "Nenastaveno",
    placeholder: "Vložte API klíč…",
    storedNote: "Uloženo bezpečně ve Správci přihlašovacích údajů Windows — nikdy se nezapisuje do config.json.",
    save: "Uložit klíč",
    saving: "Ukládám…",
    replace: "Nahradit",
    remove: "Odebrat",
    cancel: "Zrušit",
    saved: "Klíč uložen",
    removed: "Klíč odebrán",
    saveError: "Klíč se nepodařilo uložit.",
    removeError: "Klíč se nepodařilo odebrat.",
    emptyError: "Před uložením zadejte klíč.",
    show: "Zobrazit klíč",
    hide: "Skrýt klíč",
    keys: {
      sttCloudHttp: "API klíč",
      sttCloudStream: "API klíč",
      brainOpenAi: "OpenAI API klíč",
      brainOpenRouter: "OpenRouter API klíč",
      brainDeepSeek: "DeepSeek API klíč",
      brainOpenAiCompatible: "API klíč (volitelný)",
    },
  },
  voice: {
    engine: {
      title: "Engine rozpoznávání řeči",
      description: "Vyberte, kde se přepisuje váš hlas. Engine můžete kdykoli přepnout.",
    },
    engines: {
      "local-gpu": {
        name: "Lokální GPU",
        description: "faster-whisper na vaší NVIDIA GPU — rychlé, soukromé a zdarma.",
      },
      "local-cpu": {
        name: "Lokální CPU",
        description: "faster-whisper na procesoru — funguje na každém PC bez GPU.",
      },
      "native-onnx": {
        name: "Nativní ONNX",
        description: "Plánovaný nativní ONNX runtime — zatím neimplementováno; při výběru se zobrazí jasná chyba.",
      },
      "cloud-http": {
        name: "Cloud HTTP",
        description:
          "OpenAI-compatible endpoint /audio/transcriptions (Groq, OpenAI nebo lokální server).",
      },
      "cloud-stream": {
        name: "Cloud streaming",
        description: "Deepgram WebSocket session — připojí se po skončení promluvy (živé partials v runtime zatím nejsou).",
      },
      hybrid: {
        name: "Hybridní",
        description:
          "Lokální průběžné přepisy během mluvení, finální větu pak přes tvůj cloudový přepisovací endpoint (bez cloudu se vrátí na lokální engine).",
      },
    },
    settings: {
      title: "Nastavení enginu",
      description: "Doladění vybraného engine rozpoznávání řeči.",
    },
    localModel: {
      label: "Lokální model",
      hint: "Small je rychlý (~460 MB). Medium a Large potřebují více VRAM.",
      small: "Small — nejrychlejší (~460 MB)",
      medium: "Medium — vyvážený (~1,5 GB)",
      large: "Large v3 Turbo — nejpřesnější (~1,6 GB)",
    },
    device: {
      label: "Zařízení",
      hint: "Local GPU zkusí CUDA a při selhání přejde na CPU engine; local CPU CUDA nikdy nepoužívá.",
      auto: "Auto",
      cuda: "CUDA (GPU)",
      cpu: "CPU",
    },
    language: {
      label: "Jazyk rozpoznávání",
      hint: "Jaký jazyk má engine očekávat.",
      cs: "Čeština (cs)",
      en: "Angličtina (en)",
    },
    nativeNote:
      "Nativní ONNX engine zatím není implementovaný. Použij local-gpu, local-cpu, cloud-http, cloud-stream nebo hybrid.",
    cloudHttp: {
      baseUrl: {
        label: "Základní URL API",
        placeholder: "https://api.groq.com/openai/v1",
        hint: "OpenAI-compatible endpoint, který poskytuje /audio/transcriptions.",
      },
      model: {
        label: "Model přepisu",
        placeholder: "whisper-large-v3-turbo",
      },
    },
    cloudStream: {
      provider: {
        label: "Poskytovatel",
        deepgram: "Deepgram",
      },
      model: {
        label: "Streamovací model",
        placeholder: "nova-3",
      },
      hint: "Průběžný přepis využívá WebSocket spojení. API klíč je uložen ve Správci přihlašovacích údajů Windows.",
    },
    hybrid: {
      finalEngine: {
        label: "Engine finálního přepisu",
        hint: "Použije se pro přesný finální přepis poté, co přestanete mluvit.",
        cloudHttp: "Cloud HTTP",
        localGpu: "Lokální GPU (faster-whisper)",
        localCpu: "Lokální CPU (faster-whisper)",
      },
      streamLabel: "Průběžný přepis (cloud)",
    },
    test: {
      button: "Otestovat rozpoznávání řeči",
      testing: "Testuji…",
      successTitle: "Test dokončen",
      errorTitle: "Test selhal",
      hint: "Ověří, že backend přijme zvolenou konfiguraci engine.",
    },
    activation: {
      title: "Aktivace a vstup",
      description: "Určete, jak Pilot začíná a přestává poslouchat.",
    },
    handsFree: {
      title: "Hands-free",
      description:
        "Nechá mikrofon otevřený a řeč rozpozná automaticky pomocí detekce hlasové aktivity.",
    },
    pushToTalk: {
      title: "Klávesa push-to-talk",
      description: "Stiskem klávesy začnete a ukončíte nahrávání, když je hands-free vypnuté.",
      placeholder: "f9",
      hint: "Klikněte do pole a stiskněte klávesy, například F9 nebo Ctrl+Space.",
      capturing: "Stiskněte klávesy…",
      clear: "Vymazat zkratku",
    },
    streamingPartials: {
      title: "Průběžný přepis",
      description: "Zobrazovat slova na obrazovce, ještě než domluvíte (jen streamovací engine).",
    },
    vad: {
      title: "Prahová hodnota VAD",
      description: "Jak hlasitý musí být zvuk, aby se počítal jako řeč. Nižší hodnota je citlivější.",
      low: "Citlivá",
      medium: "Vyvážená",
      high: "Přísná",
    },
    silence: {
      title: "Ticho na konci řeči",
      description: "Jak dlouho Pilot počká v tichu, než dokončí vaši větu.",
      value: "{value} ms",
    },
    microphone: {
      title: "Mikrofon",
      description: "Vstupní zařízení pro hlasové příkazy.",
      label: "Vstupní zařízení",
      default: "Výchozí mikrofon",
      systemDefault: "Výchozí zařízení systému",
      fallback: "Seznam zařízení není dostupný — používá se výchozí mikrofon.",
      loading: "Hledám mikrofony…",
    },
  },
  brain: {
    privacy: {
      title: "Co opouští tento počítač",
      body: "Když mluvíš nebo spustíš úkol, Pilot pošle text požadavku, přepis řeči a (při zapnuté Vision) snímek primárního monitoru zvolenému poskytovateli: lokálnímu OpenCode na tomto počítači, nebo cloudovému poskytovateli, kterého nastavíš. API klíče zůstávají ve Windows Credential Manageru a nikdy se nezapisují do config.json. Žádná telemetrie.",
    },
    provider: {
      title: "Poskytovatel modelu",
      description:
        "Mozek převede váš požadavek na plán krok za krokem. Vyberte poskytovatele a model.",
      label: "Poskytovatel",
    },
    model: {
      label: "Model",
      hint: "Použijte tvar provider/model podle příkladů níže.",
    },
    spec: {
      label: "Uložený řetězec poskytovatele",
    },
    examples: {
      label: "Příklady",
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
          "Použije OpenCode, pokud běží, jinak přejde na offline demo plánovač.",
      },
      opencode: {
        name: "OpenCode",
        description: "Lokální služba OpenCode s vašimi nastavenými modely.",
      },
      "openai-compatible": {
        name: "OpenAI-compatible",
        description:
          "Libovolný OpenAI-compatible endpoint /chat/completions, například LM Studio nebo vLLM.",
      },
      ollama: {
        name: "Ollama",
        description: "Lokální modely z Ollamy na portu 11434.",
      },
      openrouter: {
        name: "OpenRouter",
        description: "Hostované modely mnoha výrobců přes jedno API.",
      },
      deepseek: {
        name: "DeepSeek",
        description: "Hostované chatovací modely DeepSeek.",
      },
      openai: {
        name: "OpenAI",
        description: "Hostované modely OpenAI.",
      },
      "fake:demo": {
        name: "Demo (offline)",
        description: "Žádná volání modelu — vrací pevný demo plán. Ideální pro bezpečné vyzkoušení Pilotu.",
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
      section: "Připojení OpenCode",
      urlLabel: "URL OpenCode",
      urlPlaceholder: "http://127.0.0.1:28894",
      urlHint: "Adresa lokální služby OpenCode.",
      passwordFileLabel: "Cesta k service.json OpenCode",
      passwordFilePlaceholder: "%USERPROFILE%\\.config\\opencode\\service.json",
      passwordFileHint:
        "JSON soubor s heslem OpenCode ({\"password\": \"…\"}). Ponechte prázdné pro výchozí %USERPROFILE%\\.config\\opencode\\service.json.",
      autoNote:
        "Použije se, když je OpenCode detekován. Pokud neběží, Pilot přejde na offline demo plánovač.",
    },
    openaiCompatible: {
      baseUrlLabel: "Základní URL OpenAI-compatible",
      baseUrlPlaceholder: "http://127.0.0.1:1234/v1",
      baseUrlHint:
        "Základní URL OpenAI-compatible endpointu, například LM Studio nebo vLLM. Ponechte prázdné pro použití proměnné prostředí PILOT_OPENAI_BASE_URL.",
    },
    ollama: {
      baseUrlLabel: "URL Ollamy",
      baseUrlPlaceholder: "http://127.0.0.1:11434/v1",
      baseUrlHint:
        "URL serveru Ollama. Ponechte prázdné pro použití OLLAMA_BASE_URL nebo výchozí http://127.0.0.1:11434/v1.",
    },
    compatNote:
      "Adresa ze pole v Nastavení výše se použije, pokud je vyplněná; když je prázdná, Pilot se vrátí k proměnné prostředí PILOT_OPENAI_BASE_URL. API klíč se načítá ze zabezpečeného úložiště.",
    ollamaNote:
      "URL Ollamy z pole v Nastavení výše se použije, pokud je vyplněná; když je prázdná, Pilot se vrátí k proměnné OLLAMA_BASE_URL a poté na http://127.0.0.1:11434/v1.",
    fakeNote: "Nepotřebuje síť ani API klíč. Pilot odpoví pevným demo plánem.",
    autoNote: "Použije lokální OpenCode, když běží; jinak přejde na offline fake:demo planner (na reálné ploše jen dry-run).",
    keyNote: "Klíč je uložen ve Správci přihlašovacích údajů Windows a nikdy se nezapisuje do config.json.",
    behaviour: {
      title: "Chování",
      description: "Jazyk, vnímání obrazovky a časování potvrzení.",
    },
    language: {
      label: "Jazyk asistenta",
      hint: "Jazyk, který Pilot používá pro plány a odpovědi.",
      cs: "Čeština",
      en: "Angličtina",
    },
    vision: {
      title: "Vidění a snímky obrazovky",
      description: "Ke každému úkolu přiložit snímek aktivní obrazovky, aby Pilot viděl to, co vy.",
    },
    confirmTimeout: {
      label: "Časový limit potvrzení",
      description: "Jak dlouho Pilot čeká na schválení rizikového kroku, než ho považuje za zamítnutý.",
      value: "{value} s",
    },
    fastModel: {
      label: "Rychlý model",
      description: "Vyhrazeno pro budoucí rychlé směrování (jen se ukládá; zatím se nepoužívá).",
      placeholder: "např. deepseek/deepseek-flash",
    },
    test: {
      button: "Otestovat připojení",
      testing: "Testuji…",
      successTitle: "Kontrola připojení prošla",
      errorTitle: "Kontrola připojení selhala",
      hint: "Spustí preflight kontrolu poskytovatele bez odeslání úkolu.",
    },
  },
  mcp: {
    requiredNote:
      "Tray aplikace spouští ověřený lokální HTTP MCP server na http://127.0.0.1:<port>/mcp, když je server zapnutý a je uložen přístupový token (POST JSON-RPC 2.0 s hlavičkou Authorization: Bearer <token>). Stdio můstek dál funguje přes pilot serve + pilot mcp.",
    server: {
      title: "MCP server",
      description:
        "Zpřístupněte úkoly Pilotu programovacím agentům, jako jsou Claude Code, Codex a Cursor, přes lokální HTTP endpoint tray aplikace nebo stdio můstek.",
    },
    enabled: {
      title: "Zapnout MCP server",
      description:
        "Povolit lokálním MCP klientům spouštět a sledovat úkoly Pilotu. Když je server zapnutý a je uložen token, tray aplikace lokální HTTP MCP server spustí automaticky.",
    },
    endpoint: {
      label: "Lokální endpoint",
      note: "POST JSON-RPC 2.0 · hlavička Authorization: Bearer <token>",
    },
    port: {
      title: "Port serveru",
      description: "Lokální port pro HTTP MCP server tray aplikace (1024–65535).",
      invalid: "Zadejte port v rozmezí 1024 až 65535.",
    },
    allowDrive: {
      title: "Povolit drive režim",
      description: "Agenti smějí ovládat myš a klávesnici. Riziková potvrzení jsou v MCP režimu stále zamítána.",
      warning: "Drive režim dává připojeným agentům skutečnou kontrolu nad vaším počítačem. Zapněte ho jen pro agenty, kterým důvěřujete.",
    },
    token: {
      title: "Přístupový token",
      description:
        "Bearer token vyžadovaný u každého požadavku na lokální HTTP MCP server (Authorization: Bearer <token>). Uloženo ve Správci přihlašovacích údajů Windows.",
      configured: "Token nastaven",
      notConfigured: "Zatím žádný token",
      generate: "Vygenerovat token",
      regenerate: "Vygenerovat nový",
      copy: "Kopírovat token",
      copied: "Zkopírováno",
      remove: "Odebrat token",
      revealNote: "Token si zkopírujte hned. Z bezpečnostních důvodů se zobrazí jen jednou a znovu ho nezobrazíme.",
      generateError: "Token se nepodařilo vygenerovat.",
      copyError: "Token se nepodařilo zkopírovat.",
      removeError: "Token se nepodařilo odebrat.",
    },
    snippets: {
      title: "Připojení agenta",
      description: "Vyberte agenta a způsob připojení a vložte úryvek do jeho konfigurace.",
      tabsLabel: "Konfigurace agenta",
      transportLabel: "Způsob připojení",
      transportStdio: "Stdio",
      transportHttp: "HTTP",
      claude: "Claude Code",
      codex: "Codex",
      cursor: "Cursor",
      claudeHint: "Spusťte tento příkaz v terminálu:",
      claudeHttpHint: "Spusťte tento příkaz v terminálu — HTTP endpoint obsluhuje tray aplikace:",
      codexHint: "Přidejte do ~/.codex/config.toml:",
      codexHttpHint: "Přidejte tento HTTP server do konfigurace MCP v Codexu (JSON):",
      cursorHint: "Přidejte do .cursor/mcp.json (nebo ~/.cursor/mcp.json):",
      cursorHttpHint: "Přidejte tento HTTP server do .cursor/mcp.json (nebo ~/.cursor/mcp.json):",
      copy: "Kopírovat úryvek",
      copied: "Zkopírováno",
      copyError: "Nepodařilo se zkopírovat do schránky.",
      drive: "Přidejte \"--allow-drive\" do args, jen pokud jste výše zapnuli drive režim.",
      driveHttp: "HTTP server automaticky používá přepínač „Povolit drive režim“ výše.",
      requiresBrain: "Stdio můstek vyžaduje běžící mozek Pilotu (pilot serve).",
      requiresTray:
        "Vyžaduje běžící tray aplikaci se zapnutým „Zapnout MCP server“ a uloženým přístupovým tokenem — tray aplikace lokální HTTP server spustí automaticky.",
      tokenPlaceholderNote:
        "Úryvek používá <token> jako zástupný symbol. Vygenerujte výše přístupový token a nahraďte <token> jím, nebo vygenerujte nový token, aby se sem doplnil.",
    },
    tools: {
      title: "Dostupné nástroje",
      description: "Každý připojený agent může volat tyto MCP nástroje.",
      note: "Rizikové kroky se v MCP režimu nikdy nepotvrzují automaticky — jsou zamítnuty. Drive režim je dostupný jen po výslovném povolení výše.",
      names: {
        pilot_run_task: "Spustí úkol v přirozeném jazyce a vrátí jeho ID.",
        pilot_task_status: "Zjistí stav a výsledek běžícího nebo dokončeného úkolu.",
        pilot_tasks: "Vypíše nedávné úkoly s jejich stavem a shrnutím.",
        pilot_stop: "Zastaví právě běžící úkol.",
        pilot_health: "Ověří, zda je mozek Pilotu dostupný a připravený.",
      },
    },
  },
  autonomy: {
    level: {
      title: "Úroveň autonomie",
      description: "Zvolte, co vše smí Pilot udělat bez ptaní. Každá akce stále prochází bezpečnostní branou.",
      current: "Aktuální úroveň: {level} · {name}",
      recommended: "Doporučené výchozí",
      badge: "Úroveň {level}",
      runs: "Bez ptaní",
      confirms: "Stále potvrzuje",
      groupsLabel: "Úroveň autonomie",
    },
    levels: {
      "0": {
        name: "Příprava",
        description: "Pilot jen plánuje a ukazuje, co by udělal. Na vašem počítači se nic nezmění.",
        runs: "Jen plánování a náhledy",
        confirms: "Nic se nevykonává",
      },
      "1": {
        name: "Potvrdit vše",
        description: "Pilot smí číst obrazovku a plánovat. Každý klik, klávesa i scroll čeká na vaše schválení.",
        runs: "Čtení obrazovky a plánování",
        confirms: "Každý akční řádek (klik, psaní, scroll, …)",
      },
      "2": {
        name: "Opatrný",
        description: "Běžné klikání, scrollování a psaní do normálních polí probíhá bez ptaní. Odeslání, mazání, platby, zavírání aplikací a přihlašování se potvrzují.",
        runs: "Klikání, scrollování a psaní do běžných polí",
        confirms: "Odeslání, mazání, platby, zavírání aplikací, přihlašování",
      },
      "3": {
        name: "Samostatný",
        description: "Pilot zvládá sám i běžnou navigaci a psaní. Odesílání, mazání, platby, zavírání aplikací a změny systému zůstávají potvrzované, dokud to níže nepovolíte.",
        runs: "Běžná navigace, formuláře a psaní",
        confirms: "Mazání, platby, zavírání aplikací, změny systému",
      },
      "4": {
        name: "Plná autonomie",
        description: "Vše probíhá bez ptaní, včetně odesílání a mazání. Platby, hesla a další tvrdé limity zůstávají vypnuté, dokud je níže nezapnete.",
        runs: "Odesílání, mazání a vše ostatní",
        confirms: "Jen limity, které zapnete níže",
      },
    },
    safety: {
      title: "Bezpečnostní přepínače",
      description: "Další oprávnění, která jsou dostupná až na vyšších úrovních autonomie.",
    },
    passwords: {
      title: "Psát do polí s heslem",
      description: "Pilot smí do pole s heslem napsat znaky, které nadiktujete. Vaše hesla nikdy nečte, neukládá ani neposílá.",
      locked: "Dostupné od úrovně 3 (Samostatný).",
      warning: "Pilot nyní může psát do polí s heslem. Vaše hesla však stále nikdy nečte, neukládá ani neposílá modelu.",
    },
    send: {
      title: "Odesílat bez potvrzení",
      description: "Odeslat formulář, zprávu nebo stisknout Enter bez předchozího zeptání.",
      locked: "Dostupné od úrovně 3 (Samostatný).",
      always: "Na úrovni 4 (Plná autonomie) je vždy zapnuto.",
      active: "Aktivní — Pilot smí odesílat a potvrzovat formuláře bez ptaní.",
      inactive: "Neaktivní — každé odeslání se potvrzuje.",
    },
    payments: {
      title: "Povolit platby",
      description: "Nechat Pilota dokončit nákupy a platební toky bez ptaní.",
      locked: "Dostupné pouze na úrovni 4 (Plná autonomie).",
      warning: "Pilot může dokončit nákupy a platby bez ptaní. Z vašeho účtu mohou odejít peníze — nelze to vrátit.",
    },
    notes: {
      title: "Poznámky k aplikacím",
      description: "Řekněte Pilotu, jak se má chovat v konkrétní aplikaci. Poznámky se předají plánovači, když je aplikace aktivní.",
      appLabel: "Název aplikace",
      appPlaceholder: "např. Microsoft Outlook",
      noteLabel: "Poznámka",
      notePlaceholder: "např. Nikdy neodesílat e-maily na externí domény bez zeptání",
      add: "Přidat poznámku",
      remove: "Odebrat poznámku pro {app}",
      empty: "Zatím žádné poznámky k aplikacím. Přidejte ji výše a nasměrujte Pilota v konkrétní aplikaci.",
      invalid: "Zadejte název aplikace i poznámku.",
      replaces: "Uložením existujícího názvu aplikace přepíšete její poznámku.",
    },
    audit: {
      title: "Nedávné akce",
      description: "Zde se zobrazuje přehled akcí, které Pilot provedl sám.",
      empty: "Žádné nedávné akce",
      emptyHint: "Když Pilot jedná sám, auditní záznam ukáže, co udělal a kdy.",
      loadError: "Auditní záznam se nepodařilo načíst.",
      refresh: "Obnovit",
    },
    reset: {
      title: "Obnovit autonomii",
      description: "Vrátí úroveň 2 (Opatrný), vypne volitelná oprávnění a vymaže poznámky k aplikacím.",
      button: "Obnovit výchozí hodnoty",
      done: "Nastavení autonomie bylo obnoveno na výchozí hodnoty.",
    },
  },
  appearance: {
    theme: {
      title: "Motiv",
      description: "Vyberte vzhled Pilotu. Systém sleduje motiv Windows.",
      dark: "Tmavý",
      light: "Světlý",
      system: "Systém",
      darkHint: "Hluboké neutrální plochy",
      lightHint: "Světlé a klidné plochy",
      systemHint: "Podle Windows",
    },
    accent: {
      title: "Barva akcentu",
      description: "Používá se pro zvýraznění, focus ring a overlaye při poslechu.",
    },
    accents: {
      amber: "Jantarová",
      indigo: "Indigová",
      cyan: "Azurová",
      violet: "Fialová",
    },
    overlays: {
      title: "Overlaye na obrazovce",
      description: "Jak se Pilot zobrazuje, když poslouchá a jedná na vašem počítači.",
    },
    listeningAnimation: {
      title: "Animace poslechu",
      description: "Zobrazit animovaný štítek s živým přepisem, dokud Pilot poslouchá.",
    },
    controlFrame: {
      title: "Rámeček kontroly",
      description: "Kreslit jemný svit kolem každého monitoru, když Pilot ovládá počítač.",
    },
    controlFrameOpacity: {
      title: "Průhlednost rámečku",
      description: "Jak výrazný má svit být.",
      value: "{value} %",
    },
    chipPosition: {
      title: "Pozice chipu s odpovědí",
      description: "Kde Pilot zobrazuje odpovědi na obrazovce.",
      bottom: "Dole",
      top: "Nahoře",
    },
    preview: {
      title: "Živý náhled",
      description: "Náhled overlayů se zvoleným motivem a akcentem.",
      chipTitle: "Pilot",
      chipMessage: "Shrnul jsem včerejší faktury a uložil zprávu do složky Dokumenty.",
      listening: "Poslouchám…",
      transcript: "„ukaž mi včerejší faktury“",
      controlFrame: "Pilot ovládá počítač · Esc Esc pro zastavení",
      desktop: "Náhled plochy",
    },
  },
  about: {
    hero: {
      description: "Hlasový desktopový kopilot pro Windows. Mluvte přirozeně a Pilot naplánuje a provede jednotlivé kroky s vaším svolením.",
      build: "Desktopový shell · Tauri 2 · React 19",
    },
    paths: {
      title: "Aplikace",
      description: "Kde Pilot uchovává své soubory a na jaké platformě běží.",
      version: "Verze",
      configPath: "Konfigurační soubor",
      dataDir: "Datová složka",
      platform: "Platforma",
      openConfigFolder: "Otevřít složku s konfigurací",
      openReadme: "Otevřít README",
      openError: "Akci se nepodařilo dokončit.",
    },
    diagnostics: {
      title: "Diagnostika",
      description: "Rychlý přehled stavu instalace Pilotu ve stylu příkazu doctor.",
      run: "Spustit diagnostiku",
      running: "Spouštím diagnostiku…",
      error: "Diagnostiku se nepodařilo dokončit.",
      empty: "Diagnostika nevrátila žádný výstup.",
    },
    links: {
      title: "Odkazy a aktualizace",
      description: "Poznámky k vydání, dokumentace a kontrola aktualizací.",
      github: "Vydání na GitHubu",
      readme: "README",
      linksLabel: "Odkazy projektu",
    },
  },
};
