"""Konfigurace voice-pilotu. Ukládá se do config.json vedle projektu."""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass, fields
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG_PATH = ROOT / "config.json"


@dataclass
class Config:
    # --- OpenCode jako mozek ---
    service_url: str = "http://127.0.0.1:28894"
    service_password_file: str = str(Path.home() / ".config" / "opencode" / "service.json")
    provider_id: str = "deepseek"
    model_id: str = "deepseek-flash"

    # --- Uši: Whisper ---
    whisper_model: str = "large-v3"
    whisper_device: str = "cuda"
    whisper_compute: str = "float16"
    # "auto" = jazyk se pozná z řeči; jinak "cs"/"en" vynuceně
    language: str = "auto"
    sample_rate: int = 16000
    # pod tuto délku zvuku se nahrávka zahodí (mlasknutí apod.)
    min_speech_seconds: float = 0.4
    # průběžné diktování: kdy je ticho dost dlouhé na konec věty
    vad_threshold: float = 0.02
    vad_silence_seconds: float = 0.65

    # --- Hlas: TTS ---
    tts_engine: str = "auto"  # auto | edge | piper
    voice: str = "cs-CZ-VlastaNeural"
    piper_model: str = ""  # cesta k .onnx, když je prázdná, použije se výchozí
    speech_rate: str = "+0%"

    # --- Živý hovor: Gemini 4 Live ---
    # "dictation" = starý režim (Whisper + edge-tts), "live" = Gemini Live
    voice_mode: str = "dictation"
    live_model: str = "gemini-4-live"
    live_voice: str = "Zephyr"
    live_language: str = "cs-CZ"
    live_api_key_env: str = "GEMINI_API_KEY"
    # volitelně cesta k souboru s klíčem mimo repo; má přednost před env
    live_api_key_file: str = ""
    # None = výchozí zařízení Windows
    live_input_device: int | None = None
    live_output_device: int | None = None

    # --- Živý hovor: ozvěna z reproduktorů ---
    # "gate" = během přehrávání se mikrofon ztlumí (reproduktory),
    # "off"  = mikrofon jde dál (sluchátka s vlastním AEC, funguje barge-in),
    # "auto" = podle názvu výstupního zařízení pozná sluchátka a vypne gate.
    live_echo_suppression: str = "auto"
    # jak dlouho po konci přehrávání držet mikrofon ztlumený (doznění místnosti)
    live_echo_guard_ms: int = 350

    # --- Živý hovor: soukromí a cena ---
    # Lokální VAD: ticho a nečinnost se do Gemini neposílají. Před začátkem
    # řeči se pošle krátký pre-roll, aby nezmizela první slabika. Po konci
    # řeči jde ještě omezený dozvuk, ze kterého serverový VAD pozná konec věty.
    live_mic_gate: bool = True
    live_mic_gate_threshold: float = 0.008
    live_mic_preroll_ms: int = 300
    live_mic_tail_ms: int = 700
    # Orientační cena za minutu audia (USD) a tokenizace pro odhad z usage.
    live_price_input_per_min: float = 0.005
    live_price_output_per_min: float = 0.018
    live_audio_tokens_per_second: int = 32

    # --- Oči: UI Automation ---
    # cist obrazovku ze screenshotu (vision) misto UI Automation
    use_vision: bool = True

    max_elements: int = 70
    max_taskbar_elements: int = 60
    max_web_elements: int = 60
    max_steps: int = 12
    max_depth: int = 7
    ui_budget_seconds: float = 3.0
    include_all_windows: bool = True

    # --- Ovládání ---
    hotkey: str = "f9"

    def save(self) -> None:
        CONFIG_PATH.write_text(
            json.dumps(asdict(self), indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )


def load() -> Config:
    if not CONFIG_PATH.exists():
        cfg = Config()
        cfg.save()
        return cfg

    raw = json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    known = {f.name for f in fields(Config)}
    return Config(**{k: v for k, v in raw.items() if k in known})
