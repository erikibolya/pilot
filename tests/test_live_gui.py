"""GUI živý hovor: engine, okno, potvrzení a úklid.

Skutečné Gemini připojení se tady netestuje. Fake `LiveSession` a fake
worker ověřují, že Engine hovor spustí, předá události oknu a po vypnutí
zavře zvuk i vlákna. Potvrzovací test používá skutečný `Worker` a
`ConfirmBar`, takže nevratná akce opravdu čeká na člověka.
"""

from __future__ import annotations

import json
import threading
import time
from dataclasses import replace

import pytest

from pilot import config as config_mod
from pilot.actions import Action, Plan
from pilot.config import Config
from pilot.engine import Engine
from pilot.live import friendly_live_error
from pilot.worker import TaskHandle, Worker


# ------------------------------------------------------------ pomocníci


@pytest.fixture()
def cfg() -> Config:
    return Config()


class FakeLive:
    """Nahrazuje Gemini Live; drží vlákno a simuluje otevřený zvuk."""

    def __init__(self, cfg, delegate, on_event):
        self.cfg = cfg
        self.delegate = delegate
        self.on_event = on_event
        self.started = False
        self.stopped = False
        self.audio_open = False
        self._running = False
        self._thread: threading.Thread | None = None
        self.thread_name = f"fake-live-{id(self)}"

    @property
    def running(self) -> bool:
        return self._running

    def start(self) -> None:
        self.started = True
        self._running = True
        self.audio_open = True
        self._thread = threading.Thread(
            target=self._loop, daemon=True, name=self.thread_name
        )
        self._thread.start()
        self.on_event({"type": "live_state", "value": "listening"})

    def _loop(self) -> None:
        while self._running:
            time.sleep(0.005)

    def stop(self) -> None:
        self.stopped = True
        self._running = False
        self.audio_open = False
        if self._thread is not None:
            self._thread.join(timeout=1.0)
            self._thread = None

    def emit(self, payload: dict) -> None:
        self.on_event(payload)


class FakeWorker:
    def __init__(self, cfg, on_event, confirmer):
        self.cfg = cfg
        self.on_event = on_event
        self.confirmer = confirmer
        self.cancelled: list[str] = []
        self.shutdown_called = False
        self._status = "idle"

    def start(self, instruction: str, on_done=None) -> TaskHandle:
        task = TaskHandle(id="fake-task", instruction=instruction)
        self._status = "running"
        self.on_event(
            {
                "type": "worker",
                "task_id": task.id,
                "status": "running",
                "step": 1,
                "detail": "start",
                "ok": False,
            }
        )
        return task

    def status(self, task_id: str | None = None) -> dict:
        return {
            "ok": True,
            "task_id": "fake-task",
            "status": self._status,
            "step": 1,
            "detail": "",
            "instruction": "x",
        }

    def cancel(self, task_id: str | None = None) -> bool:
        self.cancelled.append(task_id or "")
        self._status = "cancelled"
        self.on_event(
            {
                "type": "worker",
                "task_id": "fake-task",
                "status": "cancelled",
                "step": 1,
                "detail": "zrušeno",
                "ok": False,
            }
        )
        return True

    def shutdown(self, timeout: float = 5.0) -> None:
        self.shutdown_called = True


class FakeBrain:
    def __init__(self, plans: list[Plan]):
        self.plans = list(plans)

    def next_step(self, goal: str, provedene: list[str], snap) -> Plan:
        return self.plans.pop(0)


def _key_file(tmp_path):
    path = tmp_path / "gemini.key"
    path.write_text("test-key\n", encoding="utf-8")
    return path


def _engine(cfg, on_event=None, live_holder=None, worker_holder=None):
    def live_factory(cfg, delegate, on_event):
        live = FakeLive(cfg, delegate, on_event)
        if live_holder is not None:
            live_holder["live"] = live
        return live

    def worker_factory(cfg, on_event, confirmer):
        worker = FakeWorker(cfg, on_event, confirmer)
        if worker_holder is not None:
            worker_holder["worker"] = worker
        return worker

    return Engine(
        cfg,
        on_event=on_event,
        live_factory=live_factory,
        worker_factory=worker_factory,
    )


def _qt():
    from PySide6.QtWidgets import QApplication

    return QApplication.instance() or QApplication([])


def _wait_for(predicate, timeout: float = 3.0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.01)
    return False


# ---------------------------------------------------------------- engine


def test_engine_zapne_a_vypne_live_a_uklidi_vse(tmp_path):
    cfg = replace(Config(), live_api_key_file=str(_key_file(tmp_path)))
    udalosti: list[dict] = []
    drzak: dict = {}
    worker_drzak: dict = {}
    engine = _engine(cfg, udalosti.append, drzak, worker_drzak)

    assert engine.start_live() is True
    live = drzak["live"]
    assert live.started and live.running and live.audio_open
    assert engine.live_running
    assert any(u.get("type") == "live" and u.get("on") is True for u in udalosti)

    engine.stop_live()

    assert live.stopped
    assert not live.audio_open
    assert not engine.live_running
    assert worker_drzak["worker"].shutdown_called is True
    assert engine.state == "idle"
    assert not any(
        t.name == live.thread_name and t.is_alive() for t in threading.enumerate()
    )


def test_start_bez_klice_ukaze_chybu_a_prepne_na_diktovani(monkeypatch):
    cfg = replace(
        Config(), live_api_key_env="VOICE_PILOT_TEST_MISSING", live_api_key_file=""
    )
    for jmeno in ("VOICE_PILOT_TEST_MISSING", "GEMINI_API_KEY", "GOOGLE_API_KEY"):
        monkeypatch.delenv(jmeno, raising=False)

    udalosti: list[dict] = []
    engine = _engine(cfg, udalosti.append)
    diktovani: list[bool] = []
    monkeypatch.setattr(engine, "start_dictation", lambda: diktovani.append(True))

    assert engine.start_live() is False
    assert diktovani == [True], "bez klíče se má přepnout na diktování"

    chyby = [
        u for u in udalosti if u.get("type") == "log" and u.get("kind") == "error"
    ]
    assert chyby, "chybějící klíč se musí hlásit jako chyba"
    assert "Gemini API klíč" in chyby[0]["text"]
    assert any(u.get("type") == "live" and u.get("on") is False for u in udalosti)
    assert engine.live_running is False


def test_start_s_neplatnym_klicem_prepne_na_diktovani(tmp_path, monkeypatch):
    cfg = replace(Config(), live_api_key_file=str(_key_file(tmp_path)))
    udalosti: list[dict] = []

    class AuthLive(FakeLive):
        def start(self) -> None:
            raise RuntimeError("invalid api key")

    engine = Engine(
        cfg,
        on_event=udalosti.append,
        live_factory=lambda c, d, o: AuthLive(c, d, o),
        worker_factory=lambda c, o, conf: FakeWorker(c, o, conf),
    )
    diktovani: list[bool] = []
    monkeypatch.setattr(engine, "start_dictation", lambda: diktovani.append(True))

    assert engine.start_live() is False
    assert diktovani == [True], "auth chyba má přepnout na diktování"
    assert engine.live_running is False

    chyby = [u for u in udalosti if u.get("type") == "live_error"]
    assert chyby, "auth chyba se musí ukázat"
    assert "API klíč" in chyby[-1]["text"], "hláška má být česky a konkrétní"
    assert chyby[-1].get("kind") == "auth"


def test_network_fatal_prepne_na_diktovani(tmp_path, monkeypatch):
    cfg = replace(Config(), live_api_key_file=str(_key_file(tmp_path)))
    udalosti: list[dict] = []
    drzak: dict = {}
    engine = _engine(cfg, udalosti.append, drzak)

    assert engine.start_live() is True
    diktovani: list[bool] = []
    monkeypatch.setattr(engine, "start_dictation", lambda: diktovani.append(True))

    engine._on_live_event(
        {
            "type": "live_state",
            "value": "fatal",
            "detail": friendly_live_error(kind="network"),
            "kind": "network",
        }
    )

    assert _wait_for(
        lambda: any(u.get("type") == "live_error" for u in udalosti)
    ), "po fatální chybě se má ukázat hláška"
    assert diktovani, "po fatální chybě se má zapnout diktování"
    assert engine.live_running is False
    assert drzak["live"].stopped is True

    chyby = [u for u in udalosti if u.get("type") == "live_error"]
    assert chyby, "síťová chyba se musí ukázat"
    assert "internet" in chyby[-1]["text"]
    assert chyby[-1].get("kind") == "network"


def test_ctrl_alt_esc_zrusi_bezici_live_ukol(tmp_path):
    cfg = replace(Config(), live_api_key_file=str(_key_file(tmp_path)))
    drzak: dict = {}
    worker_drzak: dict = {}
    engine = _engine(cfg, None, drzak, worker_drzak)

    assert engine.start_live() is True
    engine.worker.start("Smaž soubor")

    engine.abort()

    assert worker_drzak["worker"].cancelled == [""], "abort má zrušit worker"
    assert engine.state == "thinking"


def test_f9_diktovani_zustava_stejne(cfg, monkeypatch):
    created: dict = {}

    class FakeDictation:
        def __init__(self, cfg, on_utterance, on_level=None):
            self.started = False
            self.stopped = False
            created["session"] = self

        def start(self):
            self.started = True

        def stop(self):
            self.stopped = True

    monkeypatch.setattr("pilot.dictation.DictationSession", FakeDictation)
    engine = _engine(cfg)

    engine.toggle()
    assert engine.diktuje is True
    assert created["session"].started is True
    assert engine.live_running is False

    engine.toggle()
    assert engine.diktuje is False
    assert created["session"].stopped is True


def test_worker_shutdown_zastavi_a_pripoji_vlakno(cfg):
    gate = threading.Event()

    class SlowBrain(FakeBrain):
        def next_step(self, goal, provedene, snap):
            gate.wait(2.0)
            return super().next_step(goal, provedene, snap)

    worker = Worker(
        cfg,
        brain_factory=lambda: SlowBrain([Plan(done=True, say="Hotovo.")]),
        snapshot=lambda _cfg: object(),
        release=lambda _snap: None,
        execute=lambda _action, _snap: "ok",
        describe=lambda _plan, _snap: "popis",
        dangerous=lambda _plan, _snap: False,
    )

    task = worker.start("Něco")
    assert _wait_for(lambda: worker.active_threads == 1)

    worker.shutdown(timeout=0.1)
    assert task.cancelled is True

    gate.set()
    assert _wait_for(lambda: task.result is not None, timeout=2.0)
    worker.shutdown(timeout=2.0)
    assert worker.active_threads == 0


# ------------------------------------------------------------------ okno


def test_okno_ukaze_stavy_prepisy_a_worker(cfg, monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")

    from pilot.ui.window import MainWindow

    app = _qt()
    window = MainWindow(cfg, _engine(cfg))

    try:
        assert window.live_card.isHidden() is True

        window.receive({"type": "live", "on": True})
        assert window.live_button.property("live") == "on"
        assert window.live_card.isHidden() is False
        assert "živý hovor" in window.live_button.text()

        window.receive({"type": "live_state", "value": "listening"})
        window.receive({"type": "state", "value": "listening", "detail": ""})
        assert "Poslouchám" in window.state_label.text()
        assert "Poslouchám" in window.live_status.text()

        window.receive({"type": "heard_delta", "text": "Otevři "})
        window.receive({"type": "heard_delta", "text": "faktury"})
        assert "Otevři faktury" in window.live_heard.text()

        window.receive({"type": "answer_delta", "text": "Dívám se."})
        assert "Dívám se." in window.live_answer.text()

        window.receive(
            {
                "type": "worker",
                "status": "running",
                "step": 2,
                "detail": "procházím soubory",
            }
        )
        assert "Agent pracuje" in window.worker_label.text()
        assert "2" in window.worker_label.text()

        window.receive({"type": "state", "value": "speaking", "detail": ""})
        assert "Mluvím" in window.state_label.text()

        window.receive({"type": "state", "value": "thinking", "detail": ""})
        assert "Přemýšlím" in window.state_label.text()

        window.receive({"type": "live", "on": False})
        assert window.live_button.property("live") == "off"
        assert window.live_button.text() == "Živý hovor"
    finally:
        window.really_quit()
        app.processEvents()


def test_okno_ukaze_live_indikator_jen_pri_pripojeni_a_cenu(cfg, monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")

    from pilot.ui.window import MainWindow

    app = _qt()
    window = MainWindow(cfg, _engine(cfg))

    try:
        assert window.live_badge.isHidden() is True

        window.receive({"type": "live", "on": True})
        assert window.live_badge.isHidden() is True, (
            "při kliknutí se ještě nepřipojuje, indikátor nemá svítit"
        )

        window.receive({"type": "live_connected", "model": "gemini-4-live"})
        assert window.live_badge.isHidden() is False
        assert window.live_badge.text() == "LIVE"

        window.receive({"type": "live_cost", "usd": 0.004, "text": "Odhad ceny: $0,004"})
        assert "0,004" in window.live_cost.text()
        window.receive({"type": "live_cost", "usd": 0.012, "text": "Odhad ceny: $0,012"})
        assert "0,012" in window.live_cost.text(), "cena se má aktualizovat"

        window.receive({"type": "live_state", "value": "reconnecting"})
        assert window.live_badge.isHidden() is True, (
            "během reconnectu spojení neběží, indikátor má zmizet"
        )

        window.receive({"type": "live_connected", "model": "gemini-4-live"})
        assert window.live_badge.isHidden() is False

        window.receive({"type": "live", "on": False})
        assert window.live_badge.isHidden() is True
    finally:
        window.really_quit()
        app.processEvents()


def test_overlay_indikator_sviti_jen_pri_pripojeni(cfg, monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")

    from pilot.ui.overlay import LiveIndicator

    app = _qt()
    indicator = LiveIndicator()

    try:
        assert indicator.isVisible() is False
        indicator.set_connected(True)
        assert indicator.isVisible() is True
        indicator.set_cost("Odhad ceny: $0,004")
        assert indicator._cena == "Odhad ceny: $0,004"
        indicator.set_connected(False)
        assert indicator.isVisible() is False
    finally:
        indicator.close()
        app.processEvents()


def test_okno_ukaze_chybejici_klic_cesky(cfg, monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    from pilot.ui.window import MainWindow

    app = _qt()
    window = MainWindow(cfg, _engine(cfg))

    try:
        window.receive(
            {
                "type": "live_error",
                "text": "Chybí Gemini API klíč. Nastav GEMINI_API_KEY.",
            }
        )
        assert window.live_status.text() == "Chyba"
        assert "Gemini API klíč" in window.live_error.text()
        assert "Gemini API klíč" in window.log_label.text()
    finally:
        window.really_quit()
        app.processEvents()


def test_klik_bez_klice_ukaze_chybu_a_necha_diktovani(cfg, monkeypatch):
    """Skutečné tlačítko: bez klíče zůstane vidět česká chyba a F9 jede dál."""
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    for jmeno in ("GEMINI_API_KEY", "GOOGLE_API_KEY"):
        monkeypatch.delenv(jmeno, raising=False)

    vytvoreno: dict = {}

    class FakeDictation:
        def __init__(self, cfg, on_utterance, on_level=None):
            self.started = False
            self.stopped = False
            vytvoreno["session"] = self

        def start(self):
            self.started = True

        def stop(self):
            self.stopped = True

    monkeypatch.setattr("pilot.dictation.DictationSession", FakeDictation)

    from pilot.ui.window import MainWindow

    app = _qt()
    engine = _engine(cfg)
    window = MainWindow(cfg, engine)
    engine.on_event = window.receive

    try:
        window.live_button.click()

        assert engine.live_running is False
        assert engine.diktuje is True, "bez klíče se má přepnout na diktování"
        assert vytvoreno["session"].started is True
        assert window.live_button.property("live") == "off"
        assert window.live_status.text() == "Chyba", (
            "chyba se nesmí hned přepsat na Vypnuto"
        )
        assert "Gemini API klíč" in window.live_error.text()
        assert window.live_error.isHidden() is False
    finally:
        engine.shutdown()
        window.really_quit()
        app.processEvents()


def test_klik_zivy_hovor_spusti_a_uklidi(tmp_path, monkeypatch):
    """Tlačítko projde celým enginem: start, stav poslouchám, stop, úklid."""
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    cfg = replace(Config(), live_api_key_file=str(_key_file(tmp_path)))
    drzak: dict = {}
    worker_drzak: dict = {}
    engine = _engine(cfg, None, drzak, worker_drzak)

    from pilot.ui.window import MainWindow

    app = _qt()
    window = MainWindow(cfg, engine)
    engine.on_event = window.receive

    try:
        window.live_button.click()

        live = drzak["live"]
        assert engine.live_running is True
        assert live.audio_open is True
        assert window.live_button.property("live") == "on"
        assert "Poslouchám" in window.live_status.text(), (
            "po připojení nesmí zůstat Připojuji"
        )

        window.live_button.click()

        assert engine.live_running is False
        assert live.stopped is True
        assert live.audio_open is False
        assert worker_drzak["worker"].shutdown_called is True
        assert window.live_button.property("live") == "off"
        assert window.live_status.text() == "Vypnuto"
        assert not any(
            t.name == live.thread_name and t.is_alive() for t in threading.enumerate()
        )
    finally:
        engine.shutdown()
        window.really_quit()
        app.processEvents()


def test_tlacitko_zivy_hovor_zapina_a_vypina(cfg, monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")

    from pilot.ui.window import MainWindow

    class StubEngine:
        state = "idle"
        live_running = False

        def preflight(self):
            return False, "stub"

        def toggle(self):
            pass

        def toggle_live(self):
            self.live_running = not self.live_running

        def shutdown(self):
            pass

    app = _qt()
    engine = StubEngine()
    window = MainWindow(cfg, engine)

    try:
        window.live_button.click()
        assert engine.live_running is True
        assert window.live_button.property("live") == "on"
        assert window.live_card.isHidden() is False

        window.live_button.click()
        assert engine.live_running is False
        assert window.live_button.property("live") == "off"
        assert window.live_button.text() == "Živý hovor"
    finally:
        window.really_quit()
        app.processEvents()


def test_nastaveni_uloci_live_udaje_bez_klice(cfg, monkeypatch, tmp_path):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    cil = tmp_path / "config.json"
    monkeypatch.setattr(config_mod, "CONFIG_PATH", cil)

    from pilot.ui.settings import SettingsDialog

    app = _qt()
    dialog = SettingsDialog(cfg)

    try:
        dialog.live_model.setEditText("gemini-4-live")
        dialog.live_voice.setCurrentIndex(dialog.live_voice.findData("Puck"))
        dialog.live_language.setCurrentIndex(
            dialog.live_language.findData("en-US")
        )
        dialog.live_key_env.setText("MY_GEMINI_KEY")
        dialog.live_key_file.setText(str(tmp_path / "gemini.key"))

        dialog._save()

        text = cil.read_text(encoding="utf-8")
        data = json.loads(text)
        assert data["live_model"] == "gemini-4-live"
        assert data["live_voice"] == "Puck"
        assert data["live_language"] == "en-US"
        assert data["live_api_key_env"] == "MY_GEMINI_KEY"
        assert data["live_api_key_file"] == str(tmp_path / "gemini.key")
        assert "AIza" not in text, "klíč se do config.json nesmí dostat"
    finally:
        dialog.close()
        app.processEvents()


def test_nastaveni_odmitne_vlozeny_surovy_klic(cfg, monkeypatch, tmp_path):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    cil = tmp_path / "config.json"
    monkeypatch.setattr(config_mod, "CONFIG_PATH", cil)

    varovani: list = []
    monkeypatch.setattr(
        "pilot.ui.settings.QMessageBox.warning",
        lambda *args, **kwargs: varovani.append(args),
    )

    from pilot.ui.settings import SettingsDialog

    app = _qt()
    dialog = SettingsDialog(cfg)

    try:
        dialog.live_key_file.setText("AIza" + "x" * 35)
        dialog._save()

        assert varovani, "vložený klíč má vyvolat varování"
        assert not cil.exists(), "config se v tom případě nesmí uložit"
        assert cfg.live_api_key_file == "", "klíč se nesmí dostat do configu"
    finally:
        dialog.close()
        app.processEvents()


# ---------------------------------------------------------- potvrzení


def test_nevratna_akce_ceka_na_confirm_bar(cfg, monkeypatch, tmp_path):
    """Worker nesmí provést nevratnou akci, dokud ConfirmBar nepotvrdí."""
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")

    from pilot.ui.confirm import ConfirmBar, Confirmer

    app = _qt()
    confirmer = Confirmer(timeout=3.0)
    bar = ConfirmBar(confirmer)

    provedene: list[str] = []

    def worker_factory(cfg, on_event, confirm):
        return Worker(
            cfg,
            brain_factory=lambda: FakeBrain(
                [Plan(actions=[Action(type="key", keys="delete")], done=True)]
            ),
            on_event=on_event,
            confirmer=confirm,
            snapshot=lambda _cfg: object(),
            release=lambda _snap: None,
            execute=lambda action, _snap: provedene.append(action.type) or "ok",
            describe=lambda _plan, _snap: "Smazat soubor",
            dangerous=lambda _plan, _snap: True,
        )

    engine = Engine(
        replace(cfg, live_api_key_file=str(_key_file(tmp_path))),
        on_event=None,
        live_factory=lambda cfg, delegate, on_event: FakeLive(
            cfg, delegate, on_event
        ),
        worker_factory=worker_factory,
    )
    engine.confirmer = confirmer.ask
    engine.cancel_confirmation = (
        lambda: confirmer.answer(False) if confirmer.pending else None
    )

    try:
        assert engine.start_live() is True
        task = engine.worker.start("Smaž soubor")

        assert _wait_for(lambda: confirmer.pending), "ConfirmBar se neobjevil"
        for _ in range(5):
            app.processEvents()
            time.sleep(0.01)

        assert provedene == [], "bez potvrzení se nesmí nic provést"
        assert "Smazat" in bar.popis.text()
        assert bar.provest.text() == "Provést i tak"

        bar.provest.click()
        for _ in range(5):
            app.processEvents()
            time.sleep(0.01)

        assert _wait_for(lambda: task.result is not None)
        assert task.result is not None
        assert task.result.ok is True
        assert provedene == ["key"], "po potvrzení se akce má provést"
    finally:
        engine.shutdown()
        bar.close()
        app.processEvents()
