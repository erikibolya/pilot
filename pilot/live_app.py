"""Terminálový živý hovor — spike pro Gemini 4 Live + DeepSeek worker."""

from __future__ import annotations

import threading
import time

from . import config
from .live import LiveSession, preflight
from .worker import Worker

BANNER = r"""
  voice-pilot  ·  živý hovor (Gemini 4 Live)
  ------------------------------------------
  mluv česky · Ctrl+C ukončí
"""


class LivePilot:
    def __init__(self, cfg):
        self.cfg = cfg
        self._lock = threading.Lock()
        self._heard_started = False
        self._answer_started = False
        self._fatal = threading.Event()
        self.worker = Worker(
            cfg,
            on_event=self._on_worker,
            confirmer=self._potvrd,
        )
        self.live = LiveSession(cfg, delegate=self.worker, on_event=self._on_event)

    # ------------------------------------------------------------ běh

    def run(self) -> int:
        print(BANNER)

        ok, detail = preflight(self.cfg)
        if not ok:
            print("  !! " + detail.replace("\n", "\n  ") + "\n")
            return 1
        print(f"  {detail}")

        from .oc import OpenCode

        ok, detail = OpenCode(
            self.cfg.service_url,
            self.cfg.service_password_file,
            self.cfg.provider_id,
            self.cfg.model_id,
        ).preflight()
        if not ok:
            print("  !! " + detail.replace("\n", "\n  ") + "\n")
            return 1
        print(f"  {detail}")

        print("  mikrofon: výchozí zařízení Windows")
        mode = str(getattr(self.cfg, "live_echo_suppression", "auto") or "auto")
        print(f"  ozvěna: {mode} (live_echo_suppression; sluchátka → off)\n")

        try:
            self.live.start()
        except Exception as exc:
            print(f"  !! {exc}\n")
            return 1

        try:
            while not self._fatal.is_set():
                time.sleep(0.3)
        except KeyboardInterrupt:
            print("\n  ukončuji…")
        finally:
            self.live.stop()
        if self._fatal.is_set():
            print("  !! živý hovor se nepodařilo rozjet.\n")
            return 1
        return 0

    # -------------------------------------------------------- události

    def _on_event(self, payload: dict) -> None:
        kind = payload.get("type")

        if kind == "heard_delta":
            if not self._heard_started:
                self._p("  ty: ", end="")
                self._heard_started = True
            self._p(payload.get("text", ""), end="")
        elif kind == "heard":
            if self._heard_started:
                self._p("")
            self._heard_started = False
        elif kind == "answer_delta":
            if not self._answer_started:
                self._p("  pilot: ", end="")
                self._answer_started = True
            self._p(payload.get("text", ""), end="")
        elif kind == "answer":
            if self._answer_started:
                self._p("")
            self._answer_started = False
        elif kind == "live_connected":
            self._p(f"  [live] připojeno: {payload.get('model')}")
        elif kind == "live_echo":
            self._p(f"  [live] echo gate: {payload.get('mode')}")
        elif kind == "live_context_restored":
            self._p(
                f"  [live] kontext obnoven z lokálního přehledu "
                f"({payload.get('turns')} kol)"
            )
        elif kind == "live_results_resent":
            self._p(
                f"  [live] doručeno {payload.get('count')} čekajících výsledků"
            )
        elif kind == "live_state":
            state = payload.get("value")
            if state in ("connecting", "reconnecting", "error", "fatal"):
                detail = payload.get("detail", "")
                self._p(f"  [live] {state} {detail}".rstrip())
            if state == "fatal":
                self._fatal.set()
        elif kind == "tool":
            self._p(
                f"  → delegate [{payload.get('task_id')}]: "
                f"{payload.get('instruction')}"
            )
        elif kind == "worker_result":
            text = payload.get("text", "")
            if text:
                self._p(f"  [worker] {text}")

    def _on_worker(self, payload: dict) -> None:
        status = payload.get("status")
        if status in ("waiting_confirmation", "failed"):
            self._p(f"  [worker] {status}: {payload.get('detail', '')}")

    def _potvrd(self, popis: str, nebezpecna: bool) -> bool:
        """Terminálové potvrzení. V GUI ho nahradí Ctrl+Alt+Enter."""
        self._p("")
        self._p(f"  akce: {popis}")
        if nebezpecna:
            self._p("  !! tohle se nedá vzít zpět")
        try:
            odpoved = input("  provést? [a/N] ").strip().lower()
        except (EOFError, KeyboardInterrupt):
            return False
        return odpoved in ("a", "ano", "y", "yes")

    def _p(self, text: str, end: str = "\n") -> None:
        with self._lock:
            print(text, end=end, flush=True)


def run_live(cfg=None) -> int:
    return LivePilot(cfg or config.load()).run()
