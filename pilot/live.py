"""Živý hlasový režim: Gemini 4 Live jako uši a hlas, worker jako ruce.

Architektura:

    mikrofon → Gemini 4 Live ── delegate_task ──→ Worker (OpenCode/DeepSeek)
                    ↑                                      │
                    └────────── výsledek ◄─────────────────┘

Hlasový model nikdy nekliká sám. Dostane jen tři vysoké nástroje:
`delegate_task`, `get_task_status` a `cancel_task`. Skutečné ovládání
obrazovky zůstává v `Worker`u a v `actions.py`, včetně potvrzení u
nevratných akcí.
"""

from __future__ import annotations

import array
import asyncio
import base64
import math
import os
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Protocol

import sounddevice as sd
from google import genai
from google.genai import types

from .worker import TaskHandle, WorkerBusy

SAMPLE_RATE_IN = 16000
SAMPLE_RATE_OUT = 24000
CHUNK_MS = 20
FRAMES_IN = SAMPLE_RATE_IN * CHUNK_MS // 1000
FRAMES_OUT = SAMPLE_RATE_OUT * CHUNK_MS // 1000

# Odhad, o kolik později zvuk skutečně doletí z bufferu do reproduktorů.
# Používá se jen pro echo gate, ne pro časování přehrávání.
PLAYBACK_LATENCY_MS = 120

HEADPHONE_HINTS = (
    "headphone",
    "headset",
    "earphone",
    "earbud",
    "airpods",
    "buds",
    "sluchát",
    "sluchat",
)

SYSTEM_PROMPT = """\
Jsi Pilot, hlasový asistent běžící na českém Windows. Uživatel na tebe mluví
a ty mu odpovídáš nahlas. Mluv česky, krátce a přirozeně.

Nikdy sám neklikej, nepiš do aplikací ani neotvírej okna. Na každou akci na
počítači použij nástroj `delegate_task`. Ten úkol provede samostatný agent,
který vidí obrazovku a umí ovládat myš a klávesnici.

Pravidla:
- Když je úkol nejasný, zeptej se jednou krátkou otázkou.
- Když agent pracuje, řekni jen „Dělám na tom.“ a nech ho dokončit.
  Neopakuj, co dělá, a nevymýšlej si výsledek.
- Až přijde výsledek, sděl ho jednou větou. Když je to jen kliknutí nebo
  přepnutí okna, můžeš mlčet.
- U nevratných akcí (smazat, odeslat, zaplatit) řekni, že je potřeba
  potvrzení, a počkej. Potvrzení dělá uživatel klávesou, ne ty.
- Když uživatel řekne „stůj“, „zruš to“ nebo „přestaň“, zavolej
  `cancel_task`.
- Když se ptá, co se děje, zavolej `get_task_status`.
- Nevymýšlej si, že je něco hotové, dokud nepřijde výsledek.
"""


class LiveError(RuntimeError):
    pass


class Delegate(Protocol):
    def start(
        self, instruction: str, on_done: Callable[[TaskHandle], None] | None = None
    ) -> TaskHandle: ...

    def status(self, task_id: str | None = None) -> dict: ...

    def cancel(self, task_id: str | None = None) -> bool: ...


# ------------------------------------------------------------------ klíč


def resolve_api_key(cfg) -> str | None:
    """Najde Gemini klíč. Nikdy ho nevrací do logu ani do chybové hlášky."""
    key_file = str(getattr(cfg, "live_api_key_file", "") or "").strip()
    if key_file:
        path = Path(key_file).expanduser()
        if path.exists():
            value = path.read_text(encoding="utf-8").strip()
            if value:
                return value

    names = [
        str(getattr(cfg, "live_api_key_env", "") or "").strip(),
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
    ]
    for name in names:
        if name and os.environ.get(name):
            return os.environ[name]
    return None


def preflight(cfg) -> tuple[bool, str]:
    if not resolve_api_key(cfg):
        return False, (
            "Chybí Gemini API klíč.\n"
            "  Nastav proměnnou GEMINI_API_KEY, nebo cestu k souboru s klíčem\n"
            "  do `live_api_key_file` v config.json.\n"
            "  Klíč získáš na https://aistudio.google.com/apikey"
        )
    model = str(getattr(cfg, "live_model", "") or "").strip()
    if not model:
        return False, "V config.json chybí `live_model` (např. gemini-4-live)."

    # Ověří, že přibalený balíček je opravdu nainstalovaný a použitelný.
    # Instalátor ho vozí jako kolo, takže tahle kontrola odhalí rozbitou
    # instalaci dřív, než se člověk pokusí volat.
    genai_verze = getattr(genai, "__version__", "?")
    if not hasattr(types, "LiveConnectConfig"):
        return False, (
            f"Balíček google-genai {genai_verze} neobsahuje Live API.\n"
            "  Nainstaluj aktuální instalátor voice-pilotu."
        )

    return True, f"Gemini Live: {model} (google-genai {genai_verze})"


AUTH_HINTS = (
    "unauthorized",
    "permission_denied",
    "permission denied",
    "unauthenticated",
    "authentication",
    "invalid api key",
    "invalid key",
    "api key not valid",
    "api_key_invalid",
    "credentials",
    "forbidden",
    "401",
    "403",
)

NETWORK_HINTS = (
    "connection",
    "connect",
    "timeout",
    "timed out",
    "network",
    "unreachable",
    "temporarily unavailable",
    "service unavailable",
    "dns",
    "ssl",
    "websocket",
    "socket",
    "connection reset",
    "connection refused",
    "connection aborted",
    "502",
    "503",
    "504",
)


def _error_code(exc: Exception) -> int | None:
    for name in ("code", "status_code", "status"):
        value = getattr(exc, name, None)
        try:
            return int(value)
        except (TypeError, ValueError):
            continue
    return None


def classify_live_error(exc: Exception) -> str:
    """Rozdělí chybu Gemini Live na "auth", "network" nebo "other".

    Jasné rozdělení dovolí enginu ukázat českou hlášku a přepnout na
    Whisper/edge-tts dřív, než se ztratí celý hovor.
    """
    text = f"{type(exc).__name__}: {exc}".lower()
    code = _error_code(exc)

    if code in (401, 403) or any(hint in text for hint in AUTH_HINTS):
        return "auth"
    if (
        isinstance(exc, (TimeoutError, asyncio.TimeoutError, ConnectionError, OSError))
        or code in (408, 429, 500, 502, 503, 504)
        or any(hint in text for hint in NETWORK_HINTS)
    ):
        return "network"
    return "other"


def friendly_live_error(exc: Exception | None = None, kind: str | None = None) -> str:
    """Česká, konkrétní hláška pro uživatele. Nikdy neobsahuje klíč."""
    kind = kind or (classify_live_error(exc) if exc is not None else "other")
    if kind == "auth":
        return (
            "Gemini Live odmítl připojení: neplatný nebo expirovaný API klíč. "
            "Zkontroluj GEMINI_API_KEY, nebo soubor v `live_api_key_file` "
            "v config.json."
        )
    if kind == "network":
        return (
            "Nepodařilo se spojit s Gemini Live. Zkontroluj internet a zkus to "
            "znovu; hovor byl ukončen."
        )
    text = str(exc or "").strip()
    return f"Gemini Live selhal: {text}" if text else "Gemini Live selhal."


def _append_transcript(buffer: str, chunk: str) -> tuple[str, str]:
    """Přidá přepis a vrátí (nový stav, nový kus).

    Gemini posílá transcription buď po kouscích, nebo celou rostoucí větu.
    Umíme obojí, aby se text v UI nezdvojoval.
    """
    if not chunk:
        return buffer, ""
    if chunk.startswith(buffer):
        return chunk, chunk[len(buffer) :]
    return buffer + chunk, chunk


# ------------------------------------------------------ potlačení ozvěny


def _output_device_name(cfg) -> str:
    """Název výstupního zařízení pro rozhodnutí auto režimu. Nikdy nespadne."""
    try:
        info = sd.query_devices(getattr(cfg, "live_output_device", None), "output")
        return str(info.get("name") or "")
    except Exception:
        return ""


def requested_echo_mode(cfg) -> str:
    """Vrátí "gate", "off" nebo "auto" tak, jak je v configu."""
    raw = str(getattr(cfg, "live_echo_suppression", "auto") or "auto").strip().lower()
    if raw in ("gate", "on", "speakers", "reproduktory"):
        return "gate"
    if raw in ("off", "none", "headset", "sluchatka", "sluchátka"):
        return "off"
    return "auto"


def resolve_echo_mode(cfg, device_name: str | None = None) -> str:
    """Přeloží `live_echo_suppression` na "gate" nebo "off".

    - "gate" / "on" / "speakers" → mikrofon se během přehrávání ztlumí.
    - "off" / "none" / "headset" → mikrofon jde dál, barge-in zůstane.
    - "auto" (výchozí) → sluchátka podle názvu zařízení vypnou gate.
    """
    requested = requested_echo_mode(cfg)
    if requested in ("gate", "off"):
        return requested

    name = device_name if device_name is not None else _output_device_name(cfg)
    name = (name or "").lower()
    if any(hint in name for hint in HEADPHONE_HINTS):
        return "off"
    return "gate"


class EchoGuard:
    """Playback-aware mikrofonní gate.

    Gemini Live slyší sám sebe z reproduktorů a může se přerušit. Dokud
    máme ve výstupním bufferu zvuk (plus malý dozvuk zařízení a místnosti),
    posíláme do Gemini ticho místo mikrofonu. Sluchátka s vlastním AEC
    používají režim "off", takže přerušení řečí funguje dál.

    Třída je záměrně bez závislosti na sounddevice, aby šla testovat
    s falešnými hodinami.
    """

    def __init__(
        self,
        mode: str = "gate",
        tail_ms: int = 350,
        latency_ms: int = PLAYBACK_LATENCY_MS,
        clock: Callable[[], float] = time.monotonic,
    ):
        normalized = str(mode or "").strip().lower()
        self.mode = normalized if normalized in ("gate", "off") else "gate"
        self.tail_s = max(0.0, float(tail_ms) / 1000)
        self.latency_s = max(0.0, float(latency_ms) / 1000)
        self.clock = clock
        self._until = 0.0
        self._lock = threading.Lock()

    @property
    def active(self) -> bool:
        return self.mode == "gate"

    def note_playback(self, data: bytes | bytearray | int, now: float | None = None) -> None:
        """Prodluž ztlumení o dobu, kterou bude tento kus zvuku hrát."""
        if not self.active:
            return
        size = data if isinstance(data, int) else len(data)
        if size <= 0:
            return
        seconds = size / (SAMPLE_RATE_OUT * 2)  # mono int16
        moment = self.clock() if now is None else now
        with self._lock:
            self._until = max(
                self._until, moment + seconds + self.latency_s + self.tail_s
            )

    def allows_input(self, now: float | None = None) -> bool:
        if not self.active:
            return True
        moment = self.clock() if now is None else now
        with self._lock:
            return moment >= self._until

    def gate(self, data: bytes, now: float | None = None) -> bytes:
        """Vrátí buď původní vzorek, nebo stejně dlouhé ticho."""
        if not data or self.allows_input(now):
            return data
        return b"\x00" * len(data)

    def remaining(self, now: float | None = None) -> float:
        if not self.active:
            return 0.0
        moment = self.clock() if now is None else now
        with self._lock:
            return max(0.0, self._until - moment)

    def reset(self) -> None:
        with self._lock:
            self._until = 0.0


# ------------------------------------------------------ mikrofonní VAD


class MicGate:
    """Lokální gate: do Gemini jde jen řeč, ticho zůstává doma.

    Drží krátký kruhový pre-roll (posledních `preroll_ms` zvuku). Když
    hlasitost překročí práh, pošle pre-roll a teprve pak živý vzorek, aby
    nezmizela první slabika. Během nečinnosti nevrací nic, takže se do
    sítě neposílají prázdné chunky a neplatí se ticho.

    Po konci řeči ale musí do Gemini dojít krátký dozvuk (`tail_ms`).
    Serverový automatický VAD pozná konec věty jen ze skutečných vzorků
    ticha v uplinku; kdybychom po řeči přestali posílat úplně, model by
    nikdy neuzavřel tah a neodpověděl. Dozvuk je proto shora omezený —
    po něm se už neposílá nic, dokud uživatel znovu nepromluví.

    Bez závislosti na sounddevice, aby šla testovat s falešnými vzorky.
    """

    def __init__(
        self,
        enabled: bool = True,
        threshold: float = 0.008,
        preroll_ms: int = 300,
        tail_ms: int = 700,
        chunk_ms: int = CHUNK_MS,
    ):
        self.enabled = bool(enabled)
        self.threshold = max(0.0, float(threshold))
        self.chunk_ms = max(1, int(chunk_ms))
        self.tail_ms = max(0, int(tail_ms))
        self._preroll_chunks = max(0, int(preroll_ms) // self.chunk_ms)
        self._tail_chunks = max(0, self.tail_ms // self.chunk_ms)
        self._pre: list[bytes] = []
        self._speaking = False
        self._tail_left = 0

    @property
    def preroll_bytes(self) -> int:
        return sum(len(chunk) for chunk in self._pre)

    @staticmethod
    def level(data: bytes) -> float:
        """Normalizovaná hlasitost vzorku int16 (0..1)."""
        if not data:
            return 0.0
        try:
            samples = array.array("h")
            samples.frombytes(data)
        except (ValueError, TypeError):
            return 0.0
        if not samples:
            return 0.0
        stredni = sum(value * value for value in samples) / len(samples)
        return math.sqrt(stredni) / 32768.0

    def reset(self) -> None:
        """Zahodí pre-roll i rozpracovaný dozvuk (např. po výpadku)."""
        self._pre.clear()
        self._speaking = False
        self._tail_left = 0

    def process(self, data: bytes) -> list[bytes]:
        """Vrátí chunky k odeslání. Prázdný seznam = nic neposílat."""
        if not data:
            return []
        if not self.enabled:
            return [data]

        if self.level(data) >= self.threshold:
            out = self._pre
            self._pre = []
            self._speaking = True
            self._tail_left = self._tail_chunks
            return [*out, data]

        # Ticho hned po řeči: pošli omezený dozvuk, aby serverový VAD
        # poznal konec tahu. Až se dozvuk vyčerpá, ticho zase zůstane doma.
        if self._speaking and self._tail_left > 0:
            self._tail_left -= 1
            if self._tail_left == 0:
                self._speaking = False
            return [data]

        self._speaking = False
        # Nečinné ticho: podržíme ho jen jako pre-roll pro začátek řeči.
        self._pre.append(data)
        if len(self._pre) > self._preroll_chunks:
            del self._pre[: len(self._pre) - self._preroll_chunks]
        return []


# --------------------------------------------------------- odhad ceny


@dataclass(frozen=True)
class LiveCost:
    input_tokens: int = 0
    output_tokens: int = 0
    usd: float = 0.0

    def as_dict(self) -> dict:
        return {
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "usd": round(self.usd, 6),
            "text": self.text(),
        }

    def text(self) -> str:
        return f"Odhad ceny: ${self.usd:.3f}".replace(".", ",")


class CostMeter:
    """Orientační cena hovoru z `usage_metadata` od Gemini.

    Usage metadata jsou kumulativní pro session, ale během reconnectu může
    nová session začít znovu od nuly. Držíme maximum, takže odhad nikdy
    neuskočí zpět a neztratí už zaplacený čas.
    """

    def __init__(
        self,
        input_per_min: float = 0.005,
        output_per_min: float = 0.018,
        tokens_per_second: float = 32.0,
    ):
        self.input_per_min = max(0.0, float(input_per_min))
        self.output_per_min = max(0.0, float(output_per_min))
        self.tokens_per_second = max(1.0, float(tokens_per_second))
        self._input = 0
        self._output = 0
        self._cost = LiveCost()

    @staticmethod
    def _audio_tokens(details, fallback: int) -> int:
        """Když Gemini pošle rozpad podle modality, ber jen audio tokeny."""
        total = 0
        seen = False
        for item in details or []:
            modality = str(getattr(item, "modality", "") or "").upper()
            if "AUDIO" not in modality:
                continue
            seen = True
            total += int(getattr(item, "token_count", 0) or 0)
        return total if seen else fallback

    def reset(self) -> None:
        self._input = 0
        self._output = 0
        self._cost = LiveCost()

    def update(self, usage) -> LiveCost:
        prompt = int(getattr(usage, "prompt_token_count", 0) or 0)
        response = int(getattr(usage, "response_token_count", 0) or 0)
        prompt = self._audio_tokens(
            getattr(usage, "prompt_tokens_details", None), prompt
        )
        response = self._audio_tokens(
            getattr(usage, "response_tokens_details", None), response
        )
        self._input = max(self._input, prompt)
        self._output = max(self._output, response)

        input_minutes = self._input / self.tokens_per_second / 60.0
        output_minutes = self._output / self.tokens_per_second / 60.0
        usd = (
            input_minutes * self.input_per_min
            + output_minutes * self.output_per_min
        )
        self._cost = LiveCost(self._input, self._output, usd)
        return self._cost

    def snapshot(self) -> LiveCost:
        return self._cost


class ConversationMemory:
    """Krátký lokální zápisník hovoru pro obnovu po reconnectu.

    Resumption handle obnoví kontext na serveru. Když ho server odmítne
    (nebo vyprší), pošleme nové session přehled z tohoto zápisníku, aby
    ani 20+ minutový hovor neztratil, o čem se mluvilo.
    """

    def __init__(self, max_turns: int = 40, max_chars: int = 8000):
        self.max_turns = max(1, int(max_turns))
        self.max_chars = max(200, int(max_chars))
        self._turns: list[tuple[str, str]] = []

    def record(self, heard: str, answer: str) -> None:
        heard = (heard or "").strip()
        answer = (answer or "").strip()
        if not heard and not answer:
            return
        self._turns.append((heard, answer))
        while len(self._turns) > self.max_turns:
            self._turns.pop(0)
        while len(self._turns) > 1 and self._size() > self.max_chars:
            self._turns.pop(0)

    def _size(self) -> int:
        return sum(len(heard) + len(answer) + 24 for heard, answer in self._turns)

    def __len__(self) -> int:
        return len(self._turns)

    @property
    def turns(self) -> list[tuple[str, str]]:
        return list(self._turns)

    def context_prompt(self) -> str:
        if not self._turns:
            return ""
        lines = ["Pokračujeme v přerušeném hlasovém hovoru. Dosavadní průběh:"]
        for heard, answer in self._turns:
            if heard:
                lines.append(f"Uživatel: {heard}")
            if answer:
                lines.append(f"Pilot: {answer}")
        lines.append("Navazuj na to, co už bylo řečeno. Neopakuj celý přehled.")
        text = "\n".join(lines)
        if len(text) > self.max_chars:
            text = text[-self.max_chars :]
        return text


# ------------------------------------------------------------- nástroje


def delegate_tool() -> types.FunctionDeclaration:
    return types.FunctionDeclaration(
        name="delegate_task",
        description=(
            "Předá úkol ovládacímu agentovi, který vidí obrazovku a umí klikat, "
            "psát a ovládat okna. Použij pro každou akci na počítači. Agent běží "
            "asynchronně; výsledek přijde později."
        ),
        behavior=types.Behavior.NON_BLOCKING,
        parameters=types.Schema(
            type=types.Type.OBJECT,
            properties={
                "instruction": types.Schema(
                    type=types.Type.STRING,
                    description=(
                        "Co má agent udělat. Česky, konkrétně, včetně názvů "
                        "aplikací, oken a textů, které má použít."
                    ),
                ),
                "destructive": types.Schema(
                    type=types.Type.BOOLEAN,
                    description=(
                        "True, pokud může dojít ke smazání, odeslání, platbě nebo "
                        "jiné nevratné akci."
                    ),
                ),
            },
            required=["instruction"],
        ),
    )


def status_tool() -> types.FunctionDeclaration:
    return types.FunctionDeclaration(
        name="get_task_status",
        description="Vrátí, co právě dělá ovládací agent. Použij, když se uživatel ptá, jak to jde.",
        behavior=types.Behavior.BLOCKING,
        parameters=types.Schema(
            type=types.Type.OBJECT,
            properties={
                "task_id": types.Schema(
                    type=types.Type.STRING,
                    description="Id úkolu. Když chybí, vrátí se poslední úkol.",
                )
            },
        ),
    )


def cancel_tool() -> types.FunctionDeclaration:
    return types.FunctionDeclaration(
        name="cancel_task",
        description="Zruší běžící úkol ovládacího agenta.",
        behavior=types.Behavior.BLOCKING,
        parameters=types.Schema(
            type=types.Type.OBJECT,
            properties={
                "task_id": types.Schema(
                    type=types.Type.STRING,
                    description="Id úkolu. Když chybí, zruší se poslední úkol.",
                )
            },
        ),
    )


# ------------------------------------------------------------- session


class LiveSession:
    """Jeden živý hovor s Gemini 4 Live.

    Běží ve vlastním vlákně s vlastním asyncio loopem. Veřejné metody jsou
    bezpečné volat z vlákna UI.
    """

    def __init__(
        self,
        cfg,
        delegate: Delegate,
        on_event: Callable[[dict], None] | None = None,
        api_key: str | None = None,
    ):
        self.cfg = cfg
        self.delegate = delegate
        self.on_event = on_event or (lambda _payload: None)
        self.api_key = api_key or resolve_api_key(cfg)

        self._thread: threading.Thread | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._main_task: asyncio.Task | None = None
        self._session = None
        self._queue: asyncio.Queue | None = None
        self._stop = threading.Event()

        self._in_stream = None
        self._out_stream = None
        self._play_buf = bytearray()
        self._play_lock = threading.Lock()
        requested_echo = requested_echo_mode(cfg)
        self._echo_auto = requested_echo == "auto"
        self._echo: EchoGuard | None = EchoGuard(
            requested_echo if requested_echo in ("gate", "off") else "gate",
            tail_ms=int(getattr(cfg, "live_echo_guard_ms", 350) or 0),
        )
        self._mic_gate = MicGate(
            enabled=bool(getattr(cfg, "live_mic_gate", True)),
            threshold=float(getattr(cfg, "live_mic_gate_threshold", 0.008)),
            preroll_ms=int(getattr(cfg, "live_mic_preroll_ms", 300) or 0),
            tail_ms=int(getattr(cfg, "live_mic_tail_ms", 700) or 0),
        )
        self._cost = CostMeter(
            input_per_min=float(
                getattr(cfg, "live_price_input_per_min", 0.005) or 0.0
            ),
            output_per_min=float(
                getattr(cfg, "live_price_output_per_min", 0.018) or 0.0
            ),
            tokens_per_second=float(
                getattr(cfg, "live_audio_tokens_per_second", 32) or 32.0
            ),
        )

        self._session_handle: str | None = None
        self._inflight: dict[str, str] = {}  # worker task id -> function call id
        self._inflight_lock = threading.Lock()
        self._pending: dict[str, types.FunctionResponse] = {}
        self._delivering: set[str] = set()
        self._pending_lock = threading.Lock()
        self._go_away = False
        self._connections = 0

        self._memory = ConversationMemory()
        self._heard_buf = ""
        self._answer_buf = ""
        self._state = "idle"

    # ------------------------------------------------------------- API

    @property
    def running(self) -> bool:
        return bool(self._thread and self._thread.is_alive() and not self._stop.is_set())

    @property
    def memory(self) -> ConversationMemory:
        return self._memory

    @property
    def session_handle(self) -> str | None:
        return self._session_handle

    @property
    def echo_mode(self) -> str:
        return self._echo.mode if self._echo is not None else "gate"

    @property
    def cost(self) -> LiveCost:
        return self._cost.snapshot()

    @property
    def pending_responses(self) -> list[types.FunctionResponse]:
        with self._pending_lock:
            return list(self._pending.values())

    def start(self) -> None:
        if self.running:
            return
        self.api_key = self.api_key or resolve_api_key(self.cfg)
        if not self.api_key:
            raise LiveError(
                "Chybí Gemini API klíč. Nastav GEMINI_API_KEY nebo "
                "`live_api_key_file` v config.json."
            )
        self._stop.clear()
        self._cost.reset()
        self._thread = threading.Thread(
            target=self._thread_main, daemon=True, name="gemini-live"
        )
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        loop = self._loop
        task = self._main_task
        if loop is not None and task is not None and not loop.is_closed():
            try:
                loop.call_soon_threadsafe(task.cancel)
            except RuntimeError:
                pass
        if self._thread is not None:
            self._thread.join(timeout=6)
            self._thread = None
        self._close_audio()
        self._set_state("idle")

    def send_text(self, text: str) -> None:
        """Vloží textový vstup do hovoru (např. z klávesnice)."""
        text = (text or "").strip()
        if not text or self._loop is None:
            return
        asyncio.run_coroutine_threadsafe(self._send_text(text), self._loop)

    # --------------------------------------------------------- vlákno

    def _thread_main(self) -> None:
        try:
            asyncio.run(self._run())
        except Exception as exc:  # pragma: no cover - pojistka proti pádu vlákna
            kind = classify_live_error(exc)
            self._emit(
                {
                    "type": "live_state",
                    "value": "fatal",
                    "detail": friendly_live_error(exc, kind),
                    "kind": kind,
                }
            )
        finally:
            self._close_audio()

    async def _run(self) -> None:
        self._loop = asyncio.get_running_loop()
        self._main_task = asyncio.current_task()
        self._queue = asyncio.Queue(maxsize=100)

        client = genai.Client(
            api_key=self.api_key, http_options={"api_version": "v1beta"}
        )
        errors = 0
        resume_errors = 0

        while not self._stop.is_set():
            resuming = bool(self._session_handle)
            connected = False
            try:
                async with client.aio.live.connect(
                    model=self.cfg.live_model, config=self._connect_config()
                ) as session:
                    connected = True
                    resume_errors = 0
                    self._session = session
                    self._go_away = False
                    self._connections += 1
                    errors = 0

                    # Nejdřív dones výsledky, které se nestihly odeslat před
                    # výpadkem. Teprve pak otevřeme mikrofon, aby model dostal
                    # celý stav dřív, než začne poslouchat.
                    await self._flush_pending(session)
                    if not resuming:
                        await self._send_context_primer(session)

                    self._open_audio()
                    self._set_state("listening")
                    self._emit(
                        {
                            "type": "live_connected",
                            "model": self.cfg.live_model,
                            "resumed": resuming,
                            "session": self._connections,
                        }
                    )

                    sender = asyncio.create_task(self._send_loop(session))
                    receiver = asyncio.create_task(self._receive_loop(session))
                    try:
                        done, pending = await asyncio.wait(
                            [sender, receiver], return_when=asyncio.FIRST_COMPLETED
                        )
                        for task in pending:
                            task.cancel()
                        for task in done:
                            exc = task.exception()
                            if exc is not None and not self._stop.is_set():
                                raise exc
                    finally:
                        for task in (sender, receiver):
                            task.cancel()
                        self._session = None
                        self._close_audio()

            except asyncio.CancelledError:
                break
            except Exception as exc:
                if self._stop.is_set():
                    break
                errors += 1
                kind = classify_live_error(exc)
                zprava = friendly_live_error(exc, kind)

                # Když selhalo obnovení přes handle, zkusíme ho ještě jednou
                # (může jít o krátký výpadek sítě). Teprve pak novou session
                # s lokálním přehledem hovoru; handle nesmí zablokovat hovor.
                # U auth chyby nemá smysl zkoušet handle ani novou session.
                if kind != "auth" and not connected and self._session_handle:
                    resume_errors += 1
                    if resume_errors < 2:
                        self._emit(
                            {
                                "type": "live_state",
                                "value": "resuming",
                                "detail": "Obnovuji přerušenou session.",
                            }
                        )
                    else:
                        self._session_handle = None
                        resume_errors = 0
                        self._emit(
                            {
                                "type": "live_state",
                                "value": "resuming_failed",
                                "detail": "Obnovení kontextu selhalo, začínám novou session.",
                            }
                        )
                    errors = 1
                    await asyncio.sleep(1.0)
                    continue

                self._emit(
                    {
                        "type": "live_state",
                        "value": "error",
                        "detail": zprava,
                        "kind": kind,
                    }
                )
                if kind == "auth" or errors >= 3:
                    self._emit(
                        {
                            "type": "live_state",
                            "value": "fatal",
                            "detail": zprava,
                            "kind": kind,
                        }
                    )
                    break
                await asyncio.sleep(2.0)

            if self._stop.is_set():
                break
            self._set_state("connecting")
            self._clear_audio_queue()
            # go_away znamená blížící se konec session; reconnect chceme hned.
            reconnect_fast = self._go_away
            self._go_away = False
            await asyncio.sleep(0.05 if reconnect_fast else 0.5)

    async def _send_context_primer(self, session) -> None:
        """Po ztrátě handle pošle nové session lokální přehled hovoru."""
        prompt = self._memory.context_prompt()
        if not prompt:
            return
        try:
            await session.send_client_content(
                turns=types.Content(role="user", parts=[types.Part(text=prompt)]),
                turn_complete=True,
            )
            self._emit(
                {
                    "type": "live_context_restored",
                    "turns": len(self._memory),
                }
            )
        except Exception as exc:
            self._emit({"type": "live_state", "value": "error", "detail": str(exc)})

    async def _flush_pending(self, session) -> int:
        """Pošle výsledky workeru, které čekají na připojení. Vrací počet."""
        sent = 0
        for response in self.pending_responses:
            # Stejný výsledek může souběžně doručovat `_on_worker_done`
            # (worker doběhl právě během reconnectu). Doručí ho jen ten,
            # kdo získá nárok; druhý se tiše přeskočí.
            if not self._claim_delivery(response.id):
                continue
            delivered = False
            try:
                await session.send_tool_response(function_responses=[response])
                delivered = True
            except Exception as exc:
                self._emit({"type": "live_state", "value": "error", "detail": str(exc)})
                break
            finally:
                self._release_delivery(response.id, delivered)
            if delivered:
                sent += 1
        if sent:
            self._emit({"type": "live_results_resent", "count": sent})
        return sent

    def _clear_audio_queue(self) -> None:
        queue = self._queue
        if queue is None:
            return
        while not queue.empty():
            try:
                queue.get_nowait()
            except asyncio.QueueEmpty:
                break

    async def _send_text(self, text: str) -> None:
        session = self._session
        if session is not None:
            try:
                await session.send_realtime_input(text=text)
            except Exception as exc:
                self._emit({"type": "live_state", "value": "error", "detail": str(exc)})

    # ---------------------------------------------------------- audio

    def _open_audio(self) -> None:
        self._close_audio()
        if self._echo is None or self._echo_auto:
            mode = resolve_echo_mode(self.cfg, _output_device_name(self.cfg))
            tail_ms = int(getattr(self.cfg, "live_echo_guard_ms", 350) or 0)
            self._echo = EchoGuard(mode, tail_ms=tail_ms)
        self._echo.reset()
        self._mic_gate.reset()
        self._emit({"type": "live_echo", "mode": self._echo.mode})
        try:
            self._in_stream = sd.InputStream(
                samplerate=SAMPLE_RATE_IN,
                channels=1,
                dtype="int16",
                blocksize=FRAMES_IN,
                device=getattr(self.cfg, "live_input_device", None),
                callback=self._mic_callback,
            )
            self._in_stream.start()

            self._out_stream = sd.RawOutputStream(
                samplerate=SAMPLE_RATE_OUT,
                channels=1,
                dtype="int16",
                blocksize=FRAMES_OUT,
                device=getattr(self.cfg, "live_output_device", None),
                callback=self._speaker_callback,
            )
            self._out_stream.start()
        except Exception as exc:
            self._close_audio()
            raise LiveError(f"Zvukové zařízení se nepodařilo otevřít: {exc}") from exc

    def _close_audio(self) -> None:
        for name in ("_in_stream", "_out_stream"):
            stream = getattr(self, name, None)
            setattr(self, name, None)
            if stream is not None:
                try:
                    stream.stop()
                except Exception:
                    pass
                try:
                    stream.close()
                except Exception:
                    pass
        self._clear_playback()

    def _mic_callback(self, indata, _frames, _time_info, status) -> None:
        if status:
            return
        loop = self._loop
        if loop is None or self._stop.is_set():
            return
        guard = self._echo
        if guard is not None and not guard.allows_input():
            # Během přehrávání neposíláme vůbec nic: šetří to tokeny a do
            # pre-rollu se nedostanou nuly z echo gate. Zároveň zahodíme
            # rozpracovaný dozvuk, ať se po přehrávání neposílá zastaralé
            # ticho z doby před odpovědí.
            self._mic_gate.reset()
            return
        data = bytes(indata)
        for chunk in self._mic_gate.process(data):
            try:
                loop.call_soon_threadsafe(self._enqueue_audio, chunk)
            except RuntimeError:
                pass

    def _enqueue_audio(self, data: bytes) -> None:
        queue = self._queue
        if queue is None:
            return
        try:
            queue.put_nowait(data)
        except asyncio.QueueFull:
            try:
                queue.get_nowait()
            except asyncio.QueueEmpty:
                pass
            try:
                queue.put_nowait(data)
            except asyncio.QueueFull:
                pass

    def _speaker_callback(self, outdata, _frames, _time_info, _status) -> None:
        need = len(outdata)
        with self._play_lock:
            chunk = bytes(self._play_buf[:need])
            del self._play_buf[:need]
        if len(chunk) < need:
            chunk += b"\x00" * (need - len(chunk))
        outdata[:] = chunk

    def _play(self, data: bytes) -> None:
        if not data:
            return
        with self._play_lock:
            queued = len(self._play_buf)
            self._play_buf.extend(data)
            cap = SAMPLE_RATE_OUT * 2 * 30  # 30 s
            if len(self._play_buf) > cap:
                del self._play_buf[: len(self._play_buf) - cap]
        guard = self._echo
        if guard is not None:
            # Do gate se počítá i zvuk, který už byl v bufferu před tímto
            # kusem; Gemini umí poslat sekundu audia rychleji než v reálném
            # čase a mikrofon musí zůstat zavřený, dokud nedohraje.
            guard.note_playback(queued + len(data))

    def _clear_playback(self) -> None:
        with self._play_lock:
            self._play_buf.clear()
        guard = self._echo
        if guard is not None:
            guard.reset()

    # -------------------------------------------------------- příjem

    async def _send_loop(self, session) -> None:
        queue = self._queue
        if queue is None:
            return
        while not self._stop.is_set():
            chunk = await queue.get()
            if chunk is None:
                break
            await session.send_realtime_input(
                audio=types.Blob(data=chunk, mime_type="audio/pcm;rate=16000")
            )

    async def _receive_loop(self, session) -> None:
        async for message in session.receive():
            if self._stop.is_set():
                break
            if not await self._handle_server_message(session, message):
                break

    async def _handle_server_message(self, session, message) -> bool:
        """Zpracuje jednu zprávu. False znamená ukončit receive loop."""
        usage = getattr(message, "usage_metadata", None)
        if usage is not None:
            cost = self._cost.update(usage)
            self._emit({"type": "live_cost", **cost.as_dict()})

        update = message.session_resumption_update
        if update is not None and update.new_handle:
            # Handle se během hovoru mění. Vždy držíme ten nejnovější, aby
            # reconnect po 15 minutách navázal přesně tam, kde jsme skončili.
            self._session_handle = update.new_handle
            self._emit(
                {
                    "type": "live_resumption",
                    "resumable": bool(update.resumable),
                    "handle_changed": True,
                }
            )

        if message.go_away is not None:
            # go_away je normální konec 15minutové audio session. Handle už
            # máme; po návratu z receive loopu se připojíme znovu.
            self._go_away = True
            self._emit(
                {
                    "type": "live_state",
                    "value": "reconnecting",
                    "detail": "Session se blíží ke konci, připojuji znovu.",
                }
            )
            return False

        if message.server_content is not None:
            await self._handle_server_content(message.server_content)

        if message.tool_call is not None:
            await self._handle_tool_call(session, message.tool_call)

        if message.tool_call_cancellation is not None:
            self._cancel_function_calls(message.tool_call_cancellation.ids or [])

        return True

    async def _handle_server_content(self, content) -> None:
        if content.interrupted:
            self._clear_playback()
            self._answer_buf = ""
            self._set_state("listening")

        if content.input_transcription and content.input_transcription.text:
            self._heard_buf, delta = _append_transcript(
                self._heard_buf, content.input_transcription.text
            )
            if delta:
                self._emit({"type": "heard_delta", "text": delta})

        if content.output_transcription and content.output_transcription.text:
            self._answer_buf, delta = _append_transcript(
                self._answer_buf, content.output_transcription.text
            )
            if delta:
                self._emit({"type": "answer_delta", "text": delta})

        if content.model_turn is not None:
            for part in content.model_turn.parts or []:
                blob = part.inline_data
                if blob is None or not blob.data:
                    continue
                data = blob.data
                if isinstance(data, str):
                    data = base64.b64decode(data)
                self._play(data)
                self._set_state("speaking")

        if content.turn_complete:
            heard = self._heard_buf.strip()
            answer = self._answer_buf.strip()
            if heard:
                self._emit({"type": "heard", "text": heard})
            if answer:
                self._emit({"type": "answer", "text": answer})
            # Uloženo pro reconnect bez resumption handle i pro 20+ minutové
            # hovory, kde se session během dne několikrát obnovuje.
            self._memory.record(heard, answer)
            self._heard_buf = ""
            self._answer_buf = ""
            self._set_state("listening")
            self._emit({"type": "live_turn_complete"})

    # -------------------------------------------------------- nástroje

    async def _handle_tool_call(self, session, tool_call) -> None:
        responses: list[types.FunctionResponse] = []

        for call in tool_call.function_calls or []:
            name = call.name or ""
            args = call.args or {}

            if name == "delegate_task":
                instruction = str(args.get("instruction") or "").strip()
                if not instruction:
                    responses.append(
                        self._response(call, {"ok": False, "error": "chybí instrukce"})
                    )
                    continue
                try:
                    handle = self.delegate.start(
                        instruction, on_done=self._on_worker_done
                    )
                except WorkerBusy:
                    responses.append(
                        self._response(
                            call,
                            {
                                "ok": False,
                                "error": "busy",
                                "message": "Agent ještě dokončuje předchozí úkol.",
                            },
                        )
                    )
                    continue
                except Exception as exc:
                    responses.append(
                        self._response(call, {"ok": False, "error": str(exc)})
                    )
                    continue

                with self._inflight_lock:
                    self._inflight[handle.id] = call.id
                self._emit(
                    {
                        "type": "tool",
                        "name": name,
                        "instruction": instruction,
                        "task_id": handle.id,
                        "destructive": bool(args.get("destructive", False)),
                    }
                )
                # NON_BLOCKING: odpověď pošleme, až worker skončí.

            elif name == "get_task_status":
                task_id = str(args.get("task_id") or "").strip() or None
                responses.append(self._response(call, self.delegate.status(task_id)))

            elif name == "cancel_task":
                task_id = str(args.get("task_id") or "").strip() or None
                responses.append(
                    self._response(call, {"ok": self.delegate.cancel(task_id)})
                )

            else:
                responses.append(
                    self._response(
                        call, {"ok": False, "error": f"neznámý nástroj {name}"}
                    )
                )

        for response in responses:
            await self._send_response(response, session)

    def _response(
        self,
        call,
        payload: dict,
        scheduling: types.FunctionResponseScheduling = (
            types.FunctionResponseScheduling.INTERRUPT
        ),
    ) -> types.FunctionResponse:
        return types.FunctionResponse(
            id=call.id,
            name=call.name,
            response=payload,
            scheduling=scheduling,
        )

    def _cancel_function_calls(self, ids: list[str]) -> None:
        with self._inflight_lock:
            task_ids = [task_id for task_id, fc_id in self._inflight.items() if fc_id in ids]
            for task_id in task_ids:
                self._inflight.pop(task_id, None)
        with self._pending_lock:
            for response_id in ids:
                self._pending.pop(response_id, None)
        for task_id in task_ids:
            self.delegate.cancel(task_id)

    def _on_worker_done(self, task: TaskHandle) -> None:
        with self._inflight_lock:
            fc_id = self._inflight.pop(task.id, None)
        if not fc_id:
            return

        result = task.result
        payload = {
            "ok": bool(result.ok) if result else False,
            "result": result.summary if result else "",
            "cancelled": bool(task.cancelled),
            "status": task.status,
        }
        self._emit(
            {
                "type": "worker_result",
                "task_id": task.id,
                "ok": payload["ok"],
                "text": payload["result"],
                "cancelled": payload["cancelled"],
            }
        )
        response = self._result_response(fc_id, payload)
        if self._loop is None:
            self._remember_pending(response)
            return
        try:
            asyncio.run_coroutine_threadsafe(
                self._send_response(response), self._loop
            )
        except RuntimeError:
            # Loop už skončil (nebo se právě zavírá). Výsledek nezahazujeme;
            # při dalším připojení se pošle znovu.
            self._remember_pending(response)

    def _result_response(
        self, fc_id: str, payload: dict
    ) -> types.FunctionResponse:
        return types.FunctionResponse(
            id=fc_id,
            name="delegate_task",
            response=payload,
            scheduling=types.FunctionResponseScheduling.WHEN_IDLE,
        )

    def _remember_pending(self, response: types.FunctionResponse) -> None:
        with self._pending_lock:
            self._pending[response.id] = response

    def _claim_delivery(self, response_id: str) -> bool:
        """Rezervuje doručení výsledku; False = už ho doručuje někdo jiný."""
        with self._pending_lock:
            if response_id in self._delivering:
                return False
            self._delivering.add(response_id)
            return True

    def _release_delivery(self, response_id: str, delivered: bool) -> None:
        with self._pending_lock:
            self._delivering.discard(response_id)
            if delivered:
                self._pending.pop(response_id, None)

    async def _send_response(
        self, response: types.FunctionResponse, session=None
    ) -> None:
        # Nejdřív si odpověď uložíme. Když session během reconnectu chybí
        # nebo send selže, zůstane ve frontě a `_flush_pending` ji doručí,
        # jakmile je nová session připravená.
        self._remember_pending(response)
        if not self._claim_delivery(response.id):
            # Už ji doručuje `_flush_pending` po reconnectu.
            return
        delivered = False
        target = session or self._session
        if target is None:
            self._release_delivery(response.id, False)
            return
        try:
            await target.send_tool_response(function_responses=[response])
            delivered = True
        except Exception as exc:
            self._emit(
                {"type": "live_state", "value": "error", "detail": str(exc)}
            )
        finally:
            self._release_delivery(response.id, delivered)

    # ------------------------------------------------------ nastavení

    def _connect_config(self) -> types.LiveConnectConfig:
        tools = [
            types.Tool(
                function_declarations=[delegate_tool(), status_tool(), cancel_tool()]
            )
        ]
        # I první session žádá resumption config, jinak server posílá
        # `session_resumption_update` jen zřídka a po 15 minutách bychom
        # neměli čím navázat.
        resumption = types.SessionResumptionConfig(
            handle=self._session_handle or None
        )

        return types.LiveConnectConfig(
            response_modalities=["AUDIO"],
            system_instruction=types.Content(parts=[types.Part(text=SYSTEM_PROMPT)]),
            speech_config=types.SpeechConfig(
                voice_config=types.VoiceConfig(
                    prebuilt_voice_config=types.PrebuiltVoiceConfig(
                        voice_name=self.cfg.live_voice
                    )
                ),
                language_code=self.cfg.live_language,
            ),
            input_audio_transcription=types.AudioTranscriptionConfig(
                language_codes=[self.cfg.live_language]
            ),
            output_audio_transcription=types.AudioTranscriptionConfig(),
            tools=tools,
            thinking_config=types.ThinkingConfig(
                thinking_level=types.ThinkingLevel.MINIMAL
            ),
            realtime_input_config=types.RealtimeInputConfig(
                automatic_activity_detection=types.AutomaticActivityDetection(
                    silence_duration_ms=500,
                    prefix_padding_ms=20,
                )
            ),
            session_resumption=resumption,
        )

    # -------------------------------------------------------- události

    def _set_state(self, state: str) -> None:
        if state == self._state:
            return
        self._state = state
        self._emit({"type": "live_state", "value": state})

    def _emit(self, payload: dict) -> None:
        try:
            self.on_event(payload)
        except Exception:
            pass
