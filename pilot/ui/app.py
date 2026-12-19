"""Spuštění grafického režimu."""

from __future__ import annotations

import sys

from PySide6.QtCore import QObject, Qt, Signal
from PySide6.QtWidgets import QApplication

from ..engine import Engine
from ..hotkey import HotkeyWatcher
from .confirm import ConfirmBar, Confirmer
from .icons import app_icon
from .overlay import Overlays
from .tray import Tray
from .window import MainWindow


class EventBridge(QObject):
    """Převádí události z jádra (mohou přijít z vlákna) do hlavního vlákna Qt."""

    event = Signal(dict)


class HotkeyBridge(QObject):
    """Přemostí globální klávesy z vlákna pynputu do hlavního vlákna Qt."""

    started = Signal()
    stopped = Signal()
    confirm = Signal()
    cancel = Signal()


def run(cfg) -> int:
    app = QApplication(sys.argv)
    app.setApplicationName("voice-pilot")
    app.setApplicationDisplayName("voice-pilot")
    app.setWindowIcon(app_icon())
    app.setQuitOnLastWindowClosed(False)

    _set_app_id("dev.erikibolya.voicepilot")

    bridge = EventBridge()
    engine = Engine(cfg, on_event=bridge.event.emit)

    window = MainWindow(cfg, engine)
    tray = Tray(window, engine)
    overlays = Overlays()

    bridge.event.connect(window.receive)
    bridge.event.connect(tray.receive)
    tray.show()

    confirmer = Confirmer()
    bar = ConfirmBar(confirmer)  # noqa: F841 — drží se, dokud běží aplikace
    engine.confirmer = confirmer.ask
    engine.cancel_confirmation = (
        lambda: confirmer.answer(False) if confirmer.pending else None
    )

    # --- klávesa: drží se, po puštění se přestane nahrávat -----------------
    keys = HotkeyBridge()

    keys.started.connect(engine.start_dictation)
    keys.stopped.connect(engine.stop_dictation)
    keys.confirm.connect(lambda: confirmer.answer(True))

    def zrus() -> None:
        """Ctrl+Alt+Esc: zruší čekající potvrzení, jinak přeruší celý úkol."""
        if confirmer.pending:
            confirmer.answer(False)
        else:
            engine.abort()

    keys.cancel.connect(zrus)

    diktovani = {"zapnuto": False}
    zivy = {"zapnuto": False, "pripojeno": False}

    def prekryvy(payload: dict) -> None:
        """Překryvy se řídí stavem, ne vstupní cestou — platí i pro tlačítko."""
        typ = payload.get("type")

        if typ == "live":
            zivy["zapnuto"] = bool(payload.get("on"))
            zivy["pripojeno"] = False
            overlays.live_indicator(False)
            if zivy["zapnuto"]:
                overlays.end_dictation()
            return

        if typ == "live_connected":
            # Trvalý indikátor „LIVE · mikrofon → Google“ je vidět jen po
            # skutečném navázání spojení, ne už při kliknutí na tlačítko.
            zivy["pripojeno"] = True
            overlays.live_indicator(True)
            return

        if typ == "live_cost":
            overlays.live_cost(payload.get("text", ""))
            return

        if typ == "live_state":
            stav = payload.get("value")
            if stav in (
                "connecting",
                "reconnecting",
                "resuming",
                "resuming_failed",
                "idle",
                "error",
                "fatal",
            ):
                zivy["pripojeno"] = False
                overlays.live_indicator(False)
            return

        if typ == "dictation":
            diktovani["zapnuto"] = bool(payload.get("on"))
            if diktovani["zapnuto"]:
                overlays.begin_dictation()
            else:
                overlays.end_dictation()
            return

        if typ == "control":
            overlays.show_control(bool(payload.get("on")))
            return

        if typ == "state":
            stav = payload.get("value")
            if zivy["zapnuto"]:
                # Živý hovor má vlastní audio i vlastní štítek; pruh
                # „DIKTUJI“ by tady lhal. Rám ovládání řeší control výš.
                overlays.end_dictation()
                return

            if not diktovani["zapnuto"]:
                if stav == "listening":
                    overlays.begin_dictation()
                else:
                    overlays.end_dictation()

            # rám svítí, dokud AI pracuje — ne jen při samotném kliknutí
            if stav == "thinking":
                overlays.show_control(True)
            elif stav == "idle":
                overlays.show_control(False)

    engine.on_level = overlays.level
    bridge.event.connect(prekryvy)

    # most pro rozšíření v prohlížeči (webové stránky)
    try:
        from .. import bridge as _bridge

        _bridge.most().start()
    except Exception:
        pass

    # Oba modely se načítají v jednom vlákně a popořadě: Whisper i Piper
    # inicializují CUDA/DLL a souběžně to umí shodit proces.
    def prehrej() -> None:
        try:
            engine.transcriber.prewarm()
        except Exception:
            pass
        try:
            engine.speaker.prewarm()
        except Exception:
            pass

    import threading

    threading.Thread(target=prehrej, daemon=True).start()

    watcher = HotkeyWatcher(cfg.hotkey, keys.started.emit, keys.stopped.emit)
    started = watcher.start()

    if started:
        _start_confirm_hotkeys(keys)
    else:
        window.receive({"type": "log", "text": "Globální klávesu se nepodařilo zaregistrovat."})

    window.show()

    try:
        return app.exec()
    finally:
        watcher.stop()
        engine.shutdown()


def _start_confirm_hotkeys(bridge: HotkeyBridge):
    """Potvrzení a zrušení akce — samostatné, vždycky aktivní."""
    from pynput import keyboard

    try:
        listener = keyboard.GlobalHotKeys(
            {
                "<ctrl>+<alt>+enter": bridge.confirm.emit,
                "<ctrl>+<alt>+esc": bridge.cancel.emit,
            }
        )
        listener.start()
        return listener
    except Exception:
        return None


def _set_app_id(app_id: str) -> None:
    """Aby Windows ukazovaly správnou ikonu v hlavním panelu."""
    try:
        import ctypes

        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID(app_id)
    except Exception:
        pass


def render_png(path: str, cfg, theme: str = "dark", size: tuple[int, int] = (1040, 680)) -> str:
    """Vykreslí okno do PNG bez zobrazení na ploše.

    Na snímky obrazovky se nedá spolehnout — okno může být zakryté jinou
    aplikací. `QWidget.grab()` kreslí přímo do paměti.
    """
    app = QApplication.instance() or QApplication(sys.argv)

    bridge = EventBridge()
    engine = Engine(cfg, on_event=bridge.event.emit)
    window = MainWindow(cfg, engine)
    bridge.event.connect(window.receive)

    window.setAttribute(Qt.WidgetAttribute.WA_DontShowOnScreen, True)
    window.resize(*size)
    window.apply_theme(theme)
    _demo_state(window)

    window.show()
    app.processEvents()

    pixmap = window.grab()
    ok = pixmap.save(path)
    window.really_quit()
    app.processEvents()

    if not ok:
        raise RuntimeError(f"snímek se nepodařilo uložit do {path}")
    return path


def _demo_state(window) -> None:
    """Ukázkový obsah, aby snímek nebyl prázdný."""
    window.receive(
        {
            "type": "heard",
            "text": "Otevři mi složku s fakturami a řekni, kolik tam je souborů.",
            "seconds": 4.2,
        }
    )
    window.receive(
        {
            "type": "screen",
            "elements": 42,
            "window": "Faktury – Průzkumník souborů",
        }
    )
    window.receive(
        {
            "type": "answer",
            "text": (
                "Ve složce Faktury je dvanáct PDF, nejnovější je z prvního "
                "listopadu. Chceš je seřadit podle data?"
            ),
        }
    )

    # Ukázka živého hovoru: přepisy po kouscích a stav workeru.
    window.receive({"type": "live", "on": True})
    window.receive(
        {
            "type": "heard",
            "text": "Otevři složku s fakturami a zjisti, kolik tam je souborů.",
        }
    )
    window.receive(
        {
            "type": "answer",
            "text": "Dívám se do složky Faktury, hned to zjistím.",
        }
    )
    window.receive(
        {
            "type": "worker",
            "status": "running",
            "step": 2,
            "detail": "procházím soubory",
        }
    )
    window.receive({"type": "live_state", "value": "speaking"})
    window.receive({"type": "state", "value": "speaking", "detail": ""})
    window.receive({"type": "log", "text": "Živý hovor zapnutý (gemini-4-live)."})
