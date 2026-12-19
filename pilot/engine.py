"""Jádro asistenta bez uživatelského rozhraní.

`Engine` umí to samé, co dřív dělala smyčka v `app.py`, ale místo tisku
do terminálu vysílá události. Terminál i okno ho používají stejně, takže
logika kola (nahrát → přepsat → podívat se → odpovědět) existuje jednou.
"""

from __future__ import annotations

import threading
import time
from typing import Callable

import sounddevice as sd

from . import actions, eyes
from .actions import Action
from .brain import Brain
from .live import (
    LiveError,
    LiveSession,
    classify_live_error,
    friendly_live_error,
    preflight,
)
from .stt import Mic, Transcriber
from .tts import Speaker
from .worker import Worker

IDLE = "idle"
LISTENING = "listening"
THINKING = "thinking"
SPEAKING = "speaking"
ERROR = "error"


class Engine:
    """Všechno, co se děje mezi stiskem F9 a odpovědí.

    Události jsou slovníky s klíčem ``type``:
      state    {value, detail}
      heard    {text, seconds?}
      screen   {elements, window}
      answer   {text}
      log      {text, kind}
    """

    def __init__(
        self,
        cfg,
        on_event: Callable[[dict], None] | None = None,
        live_factory: Callable | None = None,
        worker_factory: Callable | None = None,
    ):
        self.cfg = cfg
        self.on_event = on_event
        self.live_factory = live_factory
        self.worker_factory = worker_factory

        self.mic = Mic(cfg.sample_rate)
        self.transcriber = Transcriber(cfg)
        self.speaker = Speaker(cfg)
        self.brain = Brain(cfg)

        self.state = IDLE
        self._busy = False
        self._diktovani = None
        self.speak_replies = True
        self.on_level = None
        self._prerusit_ukol = False

        # Živý hovor. LiveSession vzniká až při zapnutí, Worker je jeden
        # a přežívá jednotlivé úkoly.
        self._live = None
        self._live_fallback_lock = threading.Lock()
        self._live_fallback_running = False

        # Kdo potvrzuje akce. Výchozí je "ne" — bez obsluhy se nic neprovede.
        self.confirmer: Callable[[str, bool], bool] = lambda popis, nebezpecna: False
        # Volitelné: když se má zrušit čekající potvrzení (ConfirmBar).
        self.cancel_confirmation: Callable[[], None] | None = None

        self.worker = self._make_worker()

        # měření jednotlivých kroků pro diagnostiku
        self._cas_prepisu = 0.0
        self._cas_modelu = 0.0
        self._cas_hlasu = 0.0
        self._cas_prvni_zvuk = 0.0

    # ------------------------------------------------------------- stav

    def _emit(self, payload: dict) -> None:
        if self.on_event is not None:
            try:
                self.on_event(payload)
            except Exception:
                pass

    def _set_state(self, state: str, detail: str = "") -> None:
        self.state = state
        self._emit({"type": "state", "value": state, "detail": detail})

    def _log(self, text: str, kind: str = "info") -> None:
        self._emit({"type": "log", "text": text, "kind": kind})

    @property
    def is_recording(self) -> bool:
        return self.mic.is_recording

    @property
    def is_busy(self) -> bool:
        return self._busy

    @property
    def live_running(self) -> bool:
        live = self._live
        if live is None:
            return False
        try:
            return bool(getattr(live, "running", False))
        except Exception:
            return False

    # -------------------------------------------------- živý hovor

    def _make_worker(self):
        """Worker s potvrzením, které jde přes právě nastavený `confirmer`."""
        if self.worker_factory is not None:
            return self.worker_factory(
                self.cfg, self._on_worker_event, self._confirm_worker
            )
        return Worker(
            self.cfg,
            on_event=self._on_worker_event,
            confirmer=self._confirm_worker,
        )

    def _make_live(self):
        if self.live_factory is not None:
            return self.live_factory(self.cfg, self.worker, self._on_live_event)
        return LiveSession(
            self.cfg, delegate=self.worker, on_event=self._on_live_event
        )

    def start_live(self) -> bool:
        """Zapne živý hovor. Bez klíče se vrátí k diktování."""
        if self.live_running:
            return True

        # Diktování a živý hovor nesmí držet mikrofon současně.
        if self._diktovani is not None:
            self.stop_dictation()

        ok, detail = preflight(self.cfg)
        if not ok:
            # Po pádu předchozího spojení tu mohl zůstat nedoběhnutý objekt.
            stary = self._live
            self._live = None
            if stary is not None:
                try:
                    stary.stop()
                except Exception:
                    pass
            self._emit({"type": "live", "on": False})
            self._emit(
                {"type": "live_error", "text": detail, "kind": "missing_key"}
            )
            self._log(detail, "error")
            self._log("Přepínám na diktování — zmáčkni F9 a mluv.", "warn")
            self.start_dictation()
            return False

        live = self._make_live()
        self._live = live
        self._emit({"type": "live", "on": True})
        self._set_state(THINKING, "připojuji Gemini Live")
        try:
            live.start()
        except Exception as exc:
            self._live = None
            try:
                live.stop()
            except Exception:
                pass
            kind = classify_live_error(exc)
            if kind in ("auth", "network"):
                zprava = friendly_live_error(exc, kind)
            elif isinstance(exc, LiveError):
                zprava = str(exc)
            else:
                zprava = friendly_live_error(exc, kind)
            self._emit({"type": "live", "on": False})
            self._emit(
                {"type": "live_error", "text": zprava, "kind": kind or "other"}
            )
            self._log(zprava, "error")
            self._log("Přepínám na diktování — zmáčkni F9 a mluv.", "warn")
            self.start_dictation()
            return False

        self.speak_replies = True
        self._log(f"Živý hovor zapnutý ({self.cfg.live_model}).")
        return True

    def stop_live(self) -> None:
        """Ukončí hovor, zruší úkol a zavře zvuk i vlákna."""
        live = self._live
        self._live = None

        if live is not None:
            try:
                live.stop()
            except Exception as exc:
                self._log(f"Živý hovor se neuklidil čistě: {exc}", "warn")

        # Rozpracovaný úkol už nikdo nechce; potvrzení by jinak blokovalo
        # jeho vlákno až do timeoutu.
        try:
            if self.cancel_confirmation is not None:
                self.cancel_confirmation()
        except Exception:
            pass
        try:
            self.worker.shutdown()
        except Exception:
            pass

        self._emit({"type": "control", "on": False})
        self._emit({"type": "live", "on": False})
        self._set_state(LISTENING if self._diktovani else IDLE)
        self._log("Živý hovor ukončen.")

    def toggle_live(self) -> None:
        if self.live_running:
            self.stop_live()
        else:
            self.start_live()

    # -------------------------------------------------- události live

    def _on_live_event(self, payload: dict) -> None:
        """Překládá události Gemini Live do stavů a událostí okna."""
        kind = payload.get("type")

        if kind == "live_state":
            value = str(payload.get("value") or "")
            detail = str(payload.get("detail") or "")
            preklad = {
                "listening": LISTENING,
                "speaking": SPEAKING,
                "connecting": THINKING,
                "reconnecting": THINKING,
                "idle": IDLE,
                "error": ERROR,
                "fatal": ERROR,
            }
            stav = preklad.get(value)
            if stav is not None:
                self._set_state(stav, detail)
            if value in ("error", "fatal") and detail:
                self._log(f"Gemini Live: {detail}", "error")
            self._emit(payload)
            if value == "fatal":
                self._schedule_live_fallback(
                    str(payload.get("kind") or "other"), detail
                )
            return

        if kind == "live_connected":
            self._log(f"Gemini Live připojen ({payload.get('model', '')}).")
            self._emit(payload)
            return

        if kind in ("heard_delta", "answer_delta", "heard", "answer"):
            # Přepis plyne do okna; stavy už řídí live_state.
            self._emit(payload)
            return

        if kind == "tool":
            instrukce = str(payload.get("instruction") or "").strip()
            if instrukce:
                self._log(f"Agent dostal úkol: {instrukce}")
            self._set_state(THINKING, "agent pracuje")
            self._emit(payload)
            return

        if kind == "worker_result":
            text = str(payload.get("text") or "").strip()
            self._log(f"Agent: {text}" if text else "Agent dokončil úkol.")
            self._emit(payload)
            return

        self._emit(payload)

    def _schedule_live_fallback(self, kind: str, detail: str = "") -> None:
        """Po trvalé chybě ukončí Live a přepne na Whisper/edge-tts.

        Běží v samostatném vlákně: událost `fatal` vzniká ve vlákně Gemini
        Live a `stop_live()` na něj čeká, takže by se z něj nesměl volat
        přímo (uváznul by sám na sobě).
        """
        with self._live_fallback_lock:
            if self._live_fallback_running:
                return
            self._live_fallback_running = True

        zprava = (detail or "").strip() or friendly_live_error(kind=kind)
        if "Přepínám na diktování" not in zprava:
            zprava = (
                f"{zprava} Přepínám na diktování (Whisper + edge-tts); "
                "zmáčkni F9 a mluv."
            )

        def work() -> None:
            try:
                self.stop_live()
            except Exception as exc:
                self._log(f"Živý hovor se neuklidil čistě: {exc}", "warn")
            try:
                self.start_dictation()
            except Exception as exc:
                self._log(f"Diktování se nepodařilo zapnout: {exc}", "error")
            # Chybu posíláme až nakonec, aby ji případné `live: off`
            # nepřepsalo zpátky na „Vypnuto“.
            self._emit({"type": "live_error", "text": zprava, "kind": kind})
            self._log(zprava, "error")
            with self._live_fallback_lock:
                self._live_fallback_running = False

        threading.Thread(
            target=work, daemon=True, name="live-fallback"
        ).start()

    def _on_worker_event(self, payload: dict) -> None:
        status = payload.get("status")

        if status in ("running", "waiting_confirmation"):
            self._emit({"type": "control", "on": True})
            detail = (
                "čekám na potvrzení"
                if status == "waiting_confirmation"
                else f"agent pracuje (krok {payload.get('step', 0)})"
            )
            self._set_state(THINKING, detail)
        elif status in ("done", "failed", "cancelled"):
            self._emit({"type": "control", "on": False})
            if self.live_running:
                self._set_state(LISTENING)
            else:
                self._set_state(IDLE)

        self._emit(payload)

    def _confirm_worker(self, popis: str, nebezpecna: bool) -> bool:
        """Potvrzení pro worker jde stejnou cestou jako pro diktování."""
        try:
            return bool(self.confirmer(popis, nebezpecna))
        except Exception as exc:
            self._log(f"Potvrzení selhalo: {exc}", "error")
            return False

    # ------------------------------------------------------- ovládání

    def preflight(self) -> tuple[bool, str]:
        return self.brain.client.preflight()

    def toggle(self) -> None:
        """F9: zapne nebo vypne průběžné diktování."""
        if self._diktovani is not None:
            self.stop_dictation()
        else:
            self.start_dictation()

    def start_dictation(self) -> None:
        if self._diktovani is not None:
            return
        if self.live_running:
            # F9 má vždy znamenat diktování, i když zrovna běží živý hovor.
            self.stop_live()
        if self._busy:
            self._log("Počkej, ještě dodělávám předchozí dotaz.", "warn")
            return

        from .dictation import DictationSession

        self.speak_replies = False
        self._diktovani = DictationSession(
            self.cfg,
            on_utterance=self._on_utterance,
            on_level=self._uroven,
        )
        self._diktovani.start()
        self._emit({"type": "dictation", "on": True})
        self._set_state(LISTENING, "diktuji")

    def stop_dictation(self) -> None:
        if self._diktovani is None:
            return
        self._diktovani.stop()
        self._diktovani = None
        self.speak_replies = True
        self._emit({"type": "dictation", "on": False})
        self._set_state(IDLE)

    @property
    def diktuje(self) -> bool:
        return self._diktovani is not None

    def abort(self) -> None:
        """Přeruší běžící úkol: zastaví hlas, smyčku i překryv."""
        self._prerusit_ukol = True
        try:
            self.speaker.stop()
        except Exception:
            pass

        # Ctrl+Alt+Esc musí zrušit i úkol, který pro živý hovor běží ve workeru.
        zrusen_ukol = False
        if self.live_running:
            try:
                if self.cancel_confirmation is not None:
                    self.cancel_confirmation()
            except Exception:
                pass
            try:
                stav = self.worker.status()
                if stav.get("ok") and stav.get("status") in (
                    "running",
                    "waiting_confirmation",
                ):
                    zrusen_ukol = bool(self.worker.cancel())
            except Exception:
                pass

        self._log("Ruším úkol…" if zrusen_ukol else "Přerušeno.", "warn")

        if zrusen_ukol:
            self._set_state(THINKING, "ruším úkol")
            return

        if not self._busy:
            # nic neběží, tak aspoň zhasni překryv
            self._emit({"type": "control", "on": False})
            self._set_state(
                LISTENING if (self._diktovani or self.live_running) else IDLE
            )

    def _uroven(self, hodnota: float) -> None:
        if self.on_level is not None:
            try:
                self.on_level(hodnota)
            except Exception:
                pass

    def _on_utterance(self, audio) -> None:
        """Jedna věta z průběžného diktování — přepiš a hned jednej."""
        if self._busy:
            return
        self._set_state(THINKING, "přepisuji")
        try:
            text = self.transcriber.transcribe(audio)
        except Exception as exc:
            self._log(f"Přepis selhal: {exc}", "error")
            return

        if not text:
            self._set_state(LISTENING, "diktuji")
            return

        self._podle_jazyka()
        self._emit({"type": "heard", "text": text})
        self._answer(text, None)

    def start_listening(self) -> None:
        if self._busy:
            self._log("Počkej, ještě dodělávám předchozí dotaz.", "warn")
            return
        self.speaker.stop()
        sd.stop()
        _beep(880)
        try:
            self.mic.start()
        except Exception as exc:
            self._fail(f"Mikrofon se nepodařilo otevřít: {exc}")
            return
        self._set_state(LISTENING)

    def stop_listening(self) -> None:
        if not self.mic.is_recording:
            return
        audio = self.mic.stop()
        _beep(620)
        self._set_state(THINKING, "přepisuji")
        threading.Thread(target=self._turn, args=(audio,), daemon=True).start()

    def ask(self, text: str, background: bool = True) -> None:
        """Dotaz bez mikrofonu (z okna, z terminálu, z testu)."""
        text = (text or "").strip()
        if not text:
            return
        self._emit({"type": "heard", "text": text})
        self._busy = True
        self._set_state(THINKING, "model")
        if background:
            threading.Thread(target=self._answer, args=(text,), daemon=True).start()
        else:
            self._answer(text)

    # ----------------------------------------------------------- kolo

    def _turn(self, audio) -> None:
        seconds = audio.size / self.cfg.sample_rate

        # Čtení obrazovky a přepis na sobě nezávisí — běží vedle sebe.
        # Ušetří to to, co by jinak trvalo dvakrát.
        obrazovka: dict = {}

        def nacti_obrazovku() -> None:
            try:
                snap = eyes.snapshot(self.cfg)
                self._emit(
                    {
                        "type": "screen",
                        "elements": len(snap.elements),
                        "window": snap.active_title,
                    }
                )
                # COM odkazy patří tomuhle vláknu — pusťme je tady, ne jinde
                eyes.release(snap)
                obrazovka["snap"] = snap
            except Exception as exc:
                obrazovka["error"] = exc

        vlakno = threading.Thread(target=nacti_obrazovku, daemon=True)
        vlakno.start()

        t0 = time.monotonic()
        try:
            text = self.transcriber.transcribe(audio)
        except Exception as exc:
            self._fail(f"Přepis selhal: {exc}")
            return
        self._cas_prepisu = time.monotonic() - t0
        self._podle_jazyka()
        vlakno.join(timeout=self.cfg.ui_budget_seconds + 2)

        if not text:
            self._log("Nic jsem neslyšel.", "warn")
            self._emit({"type": "heard", "text": ""})
            self._set_state(IDLE)
            return

        self._emit({"type": "heard", "text": text, "seconds": round(seconds, 1)})
        self._answer(text, obrazovka.get("snap"))

    def _answer(self, text: str, snap=None) -> None:
        if getattr(self.cfg, "use_vision", True):
            self._answer_vision(text)
            return

        self._busy = True
        t0_modelu = time.monotonic()
        try:
            if snap is None:
                snap = eyes.snapshot(self.cfg)
                self._emit(
                    {
                        "type": "screen",
                        "elements": len(snap.elements),
                        "window": snap.active_title,
                    }
                )
            reply = self.brain.look_and_answer(text, snap)
        except Exception as exc:
            self._fail(f"Model neodpověděl: {exc}")
            return
        self._cas_modelu = time.monotonic() - t0_modelu

        plan = reply.plan
        if plan.error:
            self._log(f"Plán neprošel: {plan.error}", "error")

        self._emit({"type": "answer", "text": reply.say})

        if not plan.actions:
            self._speak(reply.say)
            self._done()
            return

        self._run_plan(plan, snap, reply.say, text)

    def _citac(self):
        if getattr(self, "_vision_citac", None) is None:
            from .vision import Citac

            self._vision_citac = Citac(self.cfg)
        return self._vision_citac

    def _answer_vision(self, text: str) -> None:
        """Kolo přes screenshot: model vidí obrazovku a vrací souřadnice."""
        from . import vision

        self._busy = True
        citac = self._citac()
        provedene: list[str] = []
        posledni_say = ""
        posledni_popis = ""
        opakovani = 0
        self._emit({"type": "control", "on": True})

        for krok in range(1, self.cfg.max_steps + 1):
            try:
                obrazky = vision.snimky()
                self._emit(
                    {
                        "type": "screen",
                        "elements": 0,
                        "window": f"{len(obrazky)} monitorů",
                    }
                )
                vyzva = self.brain.vision_prompt(text, provedene, obrazky)
                raw = citac.zeptej_se(vyzva, obrazky)
                plan = actions.parse(raw)
            except Exception as exc:
                self._fail(f"Vision selhal: {exc}")
                return

            if plan.error:
                self._log(f"Plán neprošel: {plan.error}", "error")
                break

            if not plan.from_json:
                # model místo JSON napsal uvažování — jednou to zkusit natvrdo
                self._log("Model nevrátil JSON, zkouším znovu.", "warn")
                try:
                    raw = citac.zeptej_se(
                        'Odpověz POUZE jedním JSON objektem, bez uvažování a bez textu okolo:\n'
                        '{"say": "", "actions": [], "done": false}\n'
                        f'Úkol: {text}\n'
                        "U každé akce uveď číslo monitoru a souřadnice v pixelech jeho snímku.",
                        obrazky,
                    )
                    plan = actions.parse(raw)
                except Exception as exc:
                    self._fail(f"Vision selhal: {exc}")
                    return

                if not plan.from_json:
                    self._log("Model stále nevrací JSON — končím, ať neklikám naslepo.", "error")
                    break

            if not plan.actions:
                self._emit({"type": "answer", "text": plan.say})
                posledni_say = plan.say
                break

            # souřadnice ze snímku daného monitoru na skutečnou obrazovku;
            # mimo obrázek nebo neznámý monitor = neklikat
            mimo = None
            for akce in plan.actions:
                if akce.x is None or akce.y is None:
                    continue
                obraz = next(
                    (o for o in obrazky if o.monitor == (akce.monitor or 1)), None
                )
                if obraz is None:
                    mimo = (akce.x, akce.y)
                    self._log(
                        f"Model chce monitor {akce.monitor}, ale vidí jen "
                        f"{[o.monitor for o in obrazky]} — neklikám.",
                        "error",
                    )
                    break
                if not (0 <= akce.x < obraz.sirka and 0 <= akce.y < obraz.vyska):
                    mimo = (akce.x, akce.y)
                    break
                akce.x, akce.y = obraz.na_obrazovku(akce.x, akce.y)

            if mimo is not None:
                self._log(
                    f"Souřadnice ({mimo[0]}, {mimo[1]}) nesedí na žádný snímek — neklikám.",
                    "error",
                )
                break

            prazdno = eyes.Snapshot()
            popis = actions.describe(plan, prazdno)
            nebezpecna = any(a.je_nebezpecna() for a in plan.actions)

            # Když model navrhne podruhé totéž, obrazovka se nezměnila a on
            # si myslí, že se nic nestalo. Šestkrát napsané „ahoj" je přesně
            # tohle. Druhé stejné kolo ukončíme.
            opakovani = opakovani + 1 if popis == posledni_popis else 0
            if opakovani >= 1:
                self._log("Stejný krok se opakuje — končím, ať to nedělám pořád dokola.", "warn")
                break
            posledni_popis = popis

            self._emit(
                {
                    "type": "plan",
                    "say": plan.say,
                    "description": popis,
                    "destructive": nebezpecna,
                    "step": krok,
                }
            )

            if nebezpecna:
                self._set_state(THINKING, "čekám na potvrzení")
                self._speak(f"Pozor, tohle se nedá vzít zpět: {popis}. Potvrdit?")
                try:
                    potvrzeno = bool(self.confirmer(popis, True))
                except Exception:
                    potvrzeno = False
                if not potvrzeno:
                    self._emit({"type": "executed", "results": [], "cancelled": True})
                    self._speak("Zrušeno.")
                    self._done()
                    return

            vysledky: list[str] = []
            for akce in plan.actions:
                try:
                    vysledky.append(actions.execute(akce, prazdno))
                    provedene.append(vysledky[-1])
                    time.sleep(0.25)
                except Exception as exc:
                    vysledky.append(f"chyba: {exc}")
                    break

            vsechno = len(vysledky) == len(plan.actions)
            self._emit(
                {
                    "type": "executed",
                    "results": vysledky,
                    "cancelled": False,
                    "ok": vsechno,
                }
            )

            if plan.say:
                posledni_say = plan.say
            if plan.done or not vsechno:
                break

            time.sleep(0.2)

        if posledni_say:
            self._speak(posledni_say)
        self._done()

    def _run_plan(self, plan, snap, say: str, cil_ukolu: str = "") -> None:
        """Smyčka k cíli: proveď krok, podívej se znovu, rozhodni další.

        Model nedostane celý plán dopředu — obrazovka se mezi kroky změní.
        Po každém kroku se čte znovu a model rozhodne, co dál, dokud neřekne
        "done" nebo nedojde rozpočet kroků.
        """
        cil_ukolu = cil_ukolu or say
        provedene: list[str] = []
        posledni_say = ""
        posledni_popis = ""
        opakovani = 0
        self._prerusit_ukol = False

        self._emit({"type": "control", "on": True})

        for krok in range(1, self.cfg.max_steps + 1):
            if self._prerusit_ukol:
                self._log("Úkol přerušen.", "warn")
                break
            if not plan.actions:
                break

            popis = actions.describe(plan, snap)
            nebezpecna = actions.je_nebezpecny(plan, snap)

            opakovani = opakovani + 1 if popis == posledni_popis else 0
            if opakovani >= 2:
                self._log("Stejný krok se opakuje, končím.", "warn")
                break
            posledni_popis = popis

            self._emit(
                {
                    "type": "plan",
                    "say": plan.say,
                    "description": popis,
                    "destructive": nebezpecna,
                    "step": krok,
                }
            )

            if nebezpecna:
                self._set_state(THINKING, "čekám na potvrzení")
                self._speak(f"Pozor, tohle se nedá vzít zpět: {popis}. Potvrdit?")
                try:
                    potvrzeno = bool(self.confirmer(popis, True))
                except Exception as exc:
                    self._log(f"Potvrzení selhalo: {exc}", "error")
                    potvrzeno = False

                if not potvrzeno:
                    self._emit({"type": "executed", "results": [], "cancelled": True})
                    self._speak("Zrušeno.")
                    self._done()
                    return

            # Čerstvý snímek v TOMTO vlákně: COM objekty z vlákna, kde se
            # četla obrazovka pro model, už nemusí existovat.
            try:
                cerstvy = eyes.snapshot(self.cfg)
            except Exception as exc:
                self._log(f"Obrazovku už nejde přečíst: {exc}", "error")
                cerstvy = None

            vysledky: list[str] = []
            vsechno = True
            for akce in plan.actions:
                try:
                    cil = self._premapuj(akce, snap, cerstvy)
                    vysledek = actions.execute(cil, cerstvy or snap)
                    vysledky.append(vysledek)
                    provedene.append(vysledek)
                    time.sleep(0.15)
                except Exception as exc:
                    vysledky.append(f"chyba: {exc}")
                    vsechno = False
                    break

            if cerstvy is not None:
                eyes.release(cerstvy)

            self._emit(
                {
                    "type": "executed",
                    "results": vysledky,
                    "cancelled": False,
                    "ok": vsechno,
                }
            )

            if not vsechno or plan.done:
                break
            if self._prerusit_ukol:
                self._log("Úkol přerušen.", "warn")
                break
            if krok >= self.cfg.max_steps:
                self._log(f"Vyčerpán rozpočet {self.cfg.max_steps} kroků.", "warn")
                break

            # nový snímek a rozhodnutí, co dál
            try:
                snap = eyes.snapshot(self.cfg)
                plan = self.brain.next_step(cil_ukolu, provedene, snap)
            except Exception as exc:
                self._log(f"Další krok se nepovedl: {exc}", "error")
                break

            if plan.error:
                self._log(f"Plán neprošel: {plan.error}", "error")
                break

            # Mluvíme jen na konci. Mezitímní „klikl jsem, přešel jsem správně“
            # je šum — uživatel to nechce poslouchat u každého kroku.
            if plan.done and plan.say:
                posledni_say = plan.say
            eyes.release(snap)

        if posledni_say:
            self._speak(posledni_say)
        elif not provedene:
            self._speak("Nepovedlo se to.")
        self._done()

    def _premapuj(self, akce, stary, novy):
        """Přeloží číslo prvku ze starého snímku do nového (podle jména a místa)."""
        if novy is None or akce.target is None:
            return akce

        puvodni = stary.by_index(akce.target)
        if puvodni is None:
            return akce

        # u webu se text nemění, ale pozice při scrollování ano — párujeme podle textu
        if puvodni.source == "cdp":
            nalezeny = novy.find_by_name(puvodni.name, source="cdp")
        else:
            nalezeny = novy.find_like(puvodni)
        if nalezeny is None:
            raise actions.ActionError(f"„{puvodni.name}“ už na obrazovce není")

        return Action(
            type=akce.type,
            target=nalezeny.index,
            text=akce.text,
            keys=akce.keys,
            direction=akce.direction,
            amount=akce.amount,
        )

    def _podle_jazyka(self) -> None:
        """Whisper poznal jazyk — podle něj nastav odpověď i hlas."""
        jazyk = getattr(self.transcriber, "last_language", "cs") or "cs"
        self.brain.override_language = jazyk
        if getattr(self.cfg, "language", "auto") == "auto":
            self.speaker.voice_override = VOZBY.get(jazyk, VOZBY["cs"])

    def _speak(self, text: str) -> None:
        if not self.speak_replies:
            return
        self._set_state(SPEAKING)
        t0 = time.monotonic()
        zaznamenano = {"t": None}

        def prvni_zvuk() -> None:
            if zaznamenano["t"] is None:
                zaznamenano["t"] = time.monotonic() - t0

        self.speaker.on_first_audio = prvni_zvuk
        try:
            self.speaker.say(text)
        except Exception as exc:
            self._log(f"Hlas selhal: {exc}", "error")
        finally:
            self.speaker.on_first_audio = None
            self._cas_hlasu += time.monotonic() - t0
            if zaznamenano["t"] is not None:
                self._cas_prvni_zvuk += zaznamenano["t"]

    def _done(self) -> None:
        self._emit({"type": "control", "on": False})
        self._busy = False
        self._set_state(LISTENING if self._diktovani else IDLE)

        if self._cas_prepisu or self._cas_modelu:
            riadok = (
                f"  kolo: přepis {self._cas_prepisu:.1f} s"
                f" · model {self._cas_modelu:.1f} s"
                f" · první zvuk {self._cas_prvni_zvuk:.1f} s"
                f" · celkem do zvuku "
                f"{self._cas_prepisu + self._cas_modelu + self._cas_prvni_zvuk:.1f} s"
            )
            print(riadok, flush=True)
            self._log(
                f"do prvního zvuku "
                f"{self._cas_prepisu + self._cas_modelu + self._cas_prvni_zvuk:.1f} s"
            )
        self._cas_prepisu = self._cas_modelu = self._cas_hlasu = 0.0
        self._cas_prvni_zvuk = 0.0

    def _fail(self, message: str) -> None:
        self._busy = False
        self._log(message, "error")
        self._set_state(ERROR, message)

    # -------------------------------------------------------- ukončení

    def shutdown(self) -> None:
        if self._live is not None:
            self.stop_live()
        else:
            try:
                self.worker.shutdown()
            except Exception:
                pass

        if self._diktovani is not None:
            self._diktovani.stop()
            self._diktovani = None
        try:
            sd.stop()
        except Exception:
            pass
        if self.mic.is_recording:
            self.mic.stop()


VOZBY = {"cs": "cs-CZ-VlastaNeural", "en": "en-US-AriaNeural"}


def _beep(frequency: int = 800, duration_ms: int = 70) -> None:
    try:
        import winsound

        winsound.Beep(frequency, duration_ms)
    except Exception:
        pass
