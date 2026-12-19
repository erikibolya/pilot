"""Lokální přepis řeči přes faster-whisper (volaný z pilot-voice).

Použití: python stt_helper.py <audio.wav> <model> <language|auto> <device|cuda|cpu>
Vypíše přepsaný text na stdout (UTF-8). Chyby jdou na stderr a kód != 0.
"""
from __future__ import annotations

import os
import sys
import wave
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
except Exception:
    pass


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
                    os.add_dll_directory(str(candidate))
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
    if peak > 1e-6:
        samples = samples * (0.9 / peak)
    return samples.astype(np.float32), rate


def main() -> int:
    if len(sys.argv) < 5:
        print("použití: stt_helper.py <wav> <model> <language> <device>", file=sys.stderr)
        return 2
    wav_path, model_name, language, device = sys.argv[1:5]
    audio, rate = read_wav(wav_path)
    if audio.size == 0:
        print("")
        return 0

    from faster_whisper import WhisperModel

    model = None
    if device.lower() != "cpu":
        enable_cuda_dlls()
        try:
            model = WhisperModel(model_name, device="cuda", compute_type="float16")
        except Exception as exc:
            print(f"GPU nedostupná ({exc}); zkouším CPU", file=sys.stderr)
            model = None
    if model is None:
        model = WhisperModel(model_name, device="cpu", compute_type="int8")

    lang = None if language.strip().lower() in ("", "auto") else language.strip()
    segments, _info = model.transcribe(
        audio,
        language=lang,
        beam_size=5,
        vad_filter=True,
        vad_parameters={"min_silence_duration_ms": 500},
        condition_on_previous_text=False,
    )
    text = " ".join(segment.text.strip() for segment in segments).strip()
    print(text)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except SystemExit:
        raise
    except Exception as exc:  # pragma: no cover - chybová cesta pro uživatele
        print(f"{type(exc).__name__}: {exc}", file=sys.stderr)
        raise SystemExit(1)
