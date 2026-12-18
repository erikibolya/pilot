"""Dlouho běžící lokální STT worker přes faster-whisper (JSON po řádcích).

Použití:
    python -u stt_worker.py <model> <language|auto> <device|auto|cuda|cpu>

Model se načte jednou při startu (cuda/float16, pokud to jde; jinak cpu/int8).
Protokol je newline-delimited JSON:

    stdin:  {"id": 1, "cmd": "warmup"}
    stdout: {"id": 1, "ok": true, "device": "cuda"}

    stdin:  {"id": 2, "wav": "C:\\\\...\\\\audio.wav", "language": "cs"}
    stdout: {"id": 2, "ok": true, "text": "Ahoj"}

    chyba:  {"id": 3, "ok": false, "error": "..."}

Na stdout jdou pouze JSON odpovědi (jedna na řádek); veškerá diagnostika
jde na stderr. Neúmyslné print() z knihoven je přesměované na stderr.
"""
from __future__ import annotations

import json
import os
import sys
import wave
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
except Exception:
    pass

# Protokolový výstup si držíme stranou; případné cizí print() půjdou na stderr.
_PROTOCOL_OUT = sys.stdout
sys.stdout = sys.stderr


_DLL_DIR_HANDLES: list = []


def enable_cuda_dlls() -> None:
    """Zpřístupní cuBLAS/cuDNN z pip balíčků (Windows je sám nenajde)."""
    try:
        import sysconfig

        site = Path(sysconfig.get_paths()["purelib"])
    except Exception:
        return
    found: list[str] = []
    for package in ("cublas", "cudnn", "cuda_nvrtc"):
        for candidate in (
            site / "nvidia" / package / "bin",
            site / "nvidia" / package / "lib",
        ):
            if candidate.exists():
                try:
                    # Keep the cookie alive for the process lifetime; otherwise
                    # CPython closes the DLL directory again immediately.
                    _DLL_DIR_HANDLES.append(os.add_dll_directory(str(candidate)))
                except Exception:
                    pass
                found.append(str(candidate))
    if found:
        os.environ["PATH"] = os.pathsep.join(found) + os.pathsep + os.environ.get("PATH", "")


def read_wav(path: str):
    import numpy as np

    with wave.open(path, "rb") as wav:
        if wav.getnchannels() != 1 or wav.getsampwidth() != 2:
            raise RuntimeError("očekávám mono 16-bit PCM WAV")
        rate = wav.getframerate()
        frames = wav.readframes(wav.getnframes())
    samples = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
    if samples.size == 0:
        return samples, rate
    peak = float(np.abs(samples).max())
    # Normalise quiet speech, but never amplify near-silent background noise
    # (that makes Whisper hallucinate).
    if 1e-3 < peak < 0.9:
        samples = samples * (0.9 / peak)
    return samples.astype(np.float32), rate


def load_model(model_name: str, device: str):
    from faster_whisper import WhisperModel

    requested = (device or "cpu").strip().lower()
    if requested not in ("auto", "cuda", "cpu"):
        print(f"neznámé zařízení `{device}`, zkouším auto", file=sys.stderr)
        requested = "auto"
    if requested != "cpu":
        enable_cuda_dlls()
        try:
            model = WhisperModel(model_name, device="cuda", compute_type="float16")
            return model, "cuda"
        except Exception as exc:
            if requested == "cuda":
                # Explicit CUDA request: fail fast so the Rust side can switch
                # to its local-cpu engine without loading the model twice.
                raise RuntimeError(
                    f"CUDA vyžadováno, ale faster-whisper na GPU nelze načíst: {exc}"
                ) from exc
            print(f"GPU nedostupná ({exc}); zkouším CPU", file=sys.stderr)
    model = WhisperModel(model_name, device="cpu", compute_type="int8")
    return model, "cpu"


def normalize_language(value) -> str | None:
    if not isinstance(value, str):
        return None
    text = value.strip()
    if not text or text.lower() == "auto":
        return None
    return text


def write_reply(payload: dict) -> None:
    _PROTOCOL_OUT.write(json.dumps(payload, ensure_ascii=False) + "\n")
    _PROTOCOL_OUT.flush()


def transcribe(model, wav_path: str, language: str | None) -> str:
    audio, _rate = read_wav(wav_path)
    if audio.size == 0:
        return ""
    segments, _info = model.transcribe(
        audio,
        language=language,
        beam_size=5,
        vad_filter=True,
        vad_parameters={"min_silence_duration_ms": 500},
        condition_on_previous_text=False,
    )
    return " ".join(segment.text.strip() for segment in segments).strip()


def main() -> int:
    if len(sys.argv) < 4:
        print(
            "použití: stt_worker.py <model> <language|auto> <device|auto|cuda|cpu>",
            file=sys.stderr,
        )
        return 2
    model_name = sys.argv[1].strip()
    default_language = sys.argv[2].strip() if len(sys.argv) > 2 else "auto"
    device = sys.argv[3].strip() if len(sys.argv) > 3 else "cpu"
    if not model_name:
        print("model nesmí být prázdný", file=sys.stderr)
        return 2

    try:
        model, actual_device = load_model(model_name, device)
    except Exception as exc:
        print(
            f"model se nepodařilo načíst ({type(exc).__name__}: {exc})",
            file=sys.stderr,
        )
        return 1
    print(
        f"stt_worker ready: model={model_name} device={actual_device}",
        file=sys.stderr,
    )

    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        req_id = None
        try:
            request = json.loads(line)
            if not isinstance(request, dict):
                raise ValueError("požadavek musí být JSON objekt")
            req_id = request.get("id")
            cmd = request.get("cmd")
            if cmd == "warmup":
                write_reply({"id": req_id, "ok": True, "device": actual_device})
                continue
            if cmd is not None:
                write_reply(
                    {"id": req_id, "ok": False, "error": f"neznámý příkaz `{cmd}`"}
                )
                continue
            wav_path = request.get("wav")
            if not isinstance(wav_path, str) or not wav_path.strip():
                write_reply(
                    {"id": req_id, "ok": False, "error": "chybí cesta k WAV (`wav`)"}
                )
                continue
            raw_language = request.get("language")
            if not isinstance(raw_language, str):
                raw_language = default_language
            language = normalize_language(raw_language)
            text = transcribe(model, wav_path, language)
            write_reply({"id": req_id, "ok": True, "text": text})
        except Exception as exc:
            write_reply(
                {"id": req_id, "ok": False, "error": f"{type(exc).__name__}: {exc}"}
            )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except SystemExit:
        raise
    except KeyboardInterrupt:
        raise SystemExit(0)
    except Exception as exc:  # pragma: no cover - chybová cesta pro uživatele
        print(f"{type(exc).__name__}: {exc}", file=sys.stderr)
        raise SystemExit(1)
