"""Testy živého režimu: Gemini Live nástroje a worker loop.

Skutečné připojení k Gemini se netestuje — na to je `run.py --live`.
Tady jde o to, že hlasový model dostane správné nástroje, že delegate
skončí ve workeru a že worker nezavolá nevratnou akci bez potvrzení.
"""

from __future__ import annotations

import asyncio
import threading
import time
from dataclasses import replace

import pytest
from google.genai import types

from pilot.actions import Action, Plan
from pilot.config import Config
from pilot.live import (
    ConversationMemory,
    CostMeter,
    EchoGuard,
    FRAMES_IN,
    LiveSession,
    MicGate,
    _append_transcript,
    classify_live_error,
    delegate_tool,
    friendly_live_error,
    preflight,
    resolve_api_key,
    resolve_echo_mode,
)
from pilot.worker import TaskHandle, Worker, WorkerBusy, WorkerResult


# ------------------------------------------------------------ nastavení


def test_live_defaults_sedí():
    cfg = Config()

    assert cfg.voice_mode == "dictation"
    assert cfg.live_model == "gemini-4-live"
    assert cfg.live_language == "cs-CZ"
    assert cfg.live_api_key_file == ""
    assert cfg.live_echo_suppression == "auto"
    assert cfg.live_echo_guard_ms == 350
    assert cfg.live_mic_gate is True
    assert cfg.live_mic_gate_threshold == 0.008
    assert cfg.live_mic_preroll_ms == 300
    assert cfg.live_mic_tail_ms == 700
    assert cfg.live_price_input_per_min == 0.005
    assert cfg.live_price_output_per_min == 0.018
    assert cfg.live_audio_tokens_per_second == 32


def test_append_transcript_umi_kousky_i_celou_vetu():
    assert _append_transcript("", "Ahoj") == ("Ahoj", "Ahoj")
    assert _append_transcript("Ahoj", " světe") == ("Ahoj světe", " světe")
    assert _append_transcript("Ahoj", "Ahoj světe") == ("Ahoj světe", " světe")


def test_connect_config_ma_hlasy_a_nastroje():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    config = live._connect_config()

    assert config.response_modalities == [types.Modality.AUDIO]
    assert config.speech_config.language_code == "cs-CZ"
    assert config.thinking_config.thinking_level == types.ThinkingLevel.MINIMAL
    declarations = config.tools[0].function_declarations
    assert [d.name for d in declarations] == [
        "delegate_task",
        "get_task_status",
        "cancel_task",
    ]
    # Resumption config musí být už při prvním připojení, jinak server
    # neposílá handle, kterým by šlo po 15 minutách navázat.
    assert config.session_resumption is not None
    assert config.session_resumption.handle is None


# ------------------------------------------------------------ ozvěna


def test_echo_guard_behem_prehravani_ztlumi_mikrofon():
    now = [100.0]
    guard = EchoGuard("gate", tail_ms=300, latency_ms=0, clock=lambda: now[0])
    vzorek = b"\x01\x02" * FRAMES_IN

    guard.note_playback(vzorek)

    assert not guard.allows_input()
    assert guard.gate(vzorek) == b"\x00" * len(vzorek)

    # Doznění: po skončení přehrávání + tail se mikrofon zase otevře.
    now[0] += 1.0
    assert guard.allows_input()
    assert guard.gate(vzorek) == vzorek


def test_echo_guard_off_nezastavi_barge_in():
    guard = EchoGuard("off", tail_ms=300, latency_ms=0)
    vzorek = b"\x01\x02" * FRAMES_IN

    guard.note_playback(vzorek)

    assert guard.allows_input()
    assert guard.gate(vzorek) == vzorek


def test_echo_rezim_auto_pozna_sluchatka():
    cfg = Config()

    assert resolve_echo_mode(cfg, "Speakers (Realtek High Definition Audio)") == "gate"
    assert resolve_echo_mode(cfg, "Headphones (WH-1000XM5)") == "off"
    assert resolve_echo_mode(cfg, "Headset Earphone (Jabra)") == "off"


def test_echo_rezim_jde_vypnout_v_configu():
    cfg = replace(Config(), live_echo_suppression="off")
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")
    live._loop = FakeLoop()
    live._queue = asyncio.Queue()
    vzorek = b"\x01\x02" * FRAMES_IN

    live._play(vzorek)

    assert live.echo_mode == "off"
    # Bez gate jde mikrofon dál i během přehrávání (barge-in).
    live._mic_callback(vzorek, 0, None, None)
    assert live._queue.get_nowait() == vzorek


def test_prehravani_zavre_mikrofon_i_v_session():
    now = [0.0]
    cfg = replace(Config(), live_echo_suppression="gate", live_echo_guard_ms=100)
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")
    live._echo = EchoGuard("gate", tail_ms=100, latency_ms=0, clock=lambda: now[0])
    live._loop = FakeLoop()
    live._queue = asyncio.Queue()
    vzorek = b"\x01\x02" * FRAMES_IN

    live._play(b"\x01\x02" * 24000)  # 1 s přehrávání
    live._mic_callback(vzorek, 0, None, None)

    assert live._queue.empty(), "během přehrávání mikrofon neposílá nic"

    now[0] += 1.2  # přehrávání i dozvuk skončily
    live._mic_callback(vzorek, 0, None, None)

    assert live._queue.get_nowait() == vzorek


def test_mic_callback_behem_prehravani_neposle_ticho():
    """Skutečná cesta mikrofonu: ozvěna ani ticho se do Gemini neposílají."""
    now = [0.0]
    cfg = replace(Config(), live_echo_suppression="gate", live_echo_guard_ms=100)
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")
    live._echo = EchoGuard("gate", tail_ms=100, latency_ms=0, clock=lambda: now[0])
    live._loop = FakeLoop()
    live._queue = asyncio.Queue()
    vzorek = b"\x01\x02" * FRAMES_IN

    live._play(b"\x01\x02" * 24000)  # 1 s přehrávání
    live._mic_callback(vzorek, 0, None, None)

    assert live._queue.empty(), "během přehrávání se nemá posílat ani ticho"

    now[0] += 1.2  # přehrávání i dozvuk skončily
    live._mic_callback(vzorek, 0, None, None)

    assert live._queue.get_nowait() == vzorek


# --------------------------------------------------------------- VAD


def _ticho() -> bytes:
    return b"\x00\x00" * FRAMES_IN


def _rec() -> bytes:
    # int16 0x1000 = 4096, normalizovaně ~0,125 — nad prahem 0,008
    return b"\x00\x10" * FRAMES_IN


def test_mic_gate_ticho_neposila_a_pred_rec_drzi_preroll():
    gate = MicGate(enabled=True, threshold=0.008, preroll_ms=100, tail_ms=600)

    for _ in range(10):
        assert gate.process(_ticho()) == [], "nečinné ticho se neposílá"

    out = gate.process(_rec())

    assert len(out) == 6, "100 ms pre-roll (5 chunků) + první řeč"
    assert out[-1] == _rec()
    assert all(chunk == _ticho() for chunk in out[:-1])
    assert gate.preroll_bytes == 0


def test_mic_gate_posle_omezeny_dozvuk_po_reci_a_pak_mlci():
    """Regrese: serverový VAD potřebuje po konci řeči slyšet ticho.

    Bez dozvuku Gemini nikdy neuzavře tah a neodpoví. Dozvuk ale musí
    skončit, aby se do sítě neposílalo nekonečné ticho.
    """
    gate = MicGate(enabled=True, threshold=0.008, preroll_ms=100, tail_ms=600)
    gate.process(_rec())  # řeč

    dozvuk: list[bytes] = []
    for _ in range(100):
        chunky = gate.process(_ticho())
        if not chunky:
            break
        dozvuk.extend(chunky)

    assert dozvuk, "po řeči se musí poslat dozvuk pro serverový VAD"
    assert len(dozvuk) == 30, "600 ms dozvuku při 20ms chuncích"
    assert all(chunk == _ticho() for chunk in dozvuk)

    for _ in range(50):
        assert gate.process(_ticho()) == [], "po dozvuku už ticho zůstává doma"


def test_mic_gate_dozvuk_je_dost_dlouhy_pro_serverovy_vad():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    vad = live._connect_config().realtime_input_config.automatic_activity_detection
    assert live._mic_gate.tail_ms >= vad.silence_duration_ms, (
        "dozvuk musí pokrýt silence_duration_ms, jinak VAD konec věty nepozná"
    )


def test_mic_gate_dozvuk_se_obnovi_pri_dalsi_reci():
    gate = MicGate(enabled=True, threshold=0.008, preroll_ms=100, tail_ms=200)
    gate.process(_rec())
    assert gate.process(_ticho()) == [_ticho()]

    # Krátká pauza uprostřed řeči: další slabika vrátí plný dozvuk.
    assert gate.process(_rec()) == [_rec()]
    dozvuk = [gate.process(_ticho()) for _ in range(10)]
    assert all(chunky == [_ticho()] for chunky in dozvuk)


def test_mic_gate_reset_zahodi_rozpracovany_dozvuk():
    """Po přehrávání/odpojení se nesmí posílat zastaralé ticho."""
    gate = MicGate(enabled=True, threshold=0.008, preroll_ms=100, tail_ms=600)
    gate.process(_rec())

    gate.reset()

    assert gate.process(_ticho()) == []
    assert gate.preroll_bytes == len(_ticho()), "ticho jde jen do pre-rollu"


def test_mic_gate_jde_vypnout():
    gate = MicGate(enabled=False)

    assert gate.process(_ticho()) == [_ticho()]
    assert gate.process(_rec()) == [_rec()]


def test_session_behem_ticha_neposle_zadny_chunk():
    cfg = replace(Config(), live_mic_gate=True, live_mic_preroll_ms=100)
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")
    live._echo = EchoGuard("off")
    live._loop = FakeLoop()
    live._queue = asyncio.Queue()

    for _ in range(30):
        live._mic_callback(_ticho(), 0, None, None)

    assert live._queue.empty(), "nečinný mikrofon se nesmí streamovat do Google"

    live._mic_callback(_rec(), 0, None, None)

    odeslane = []
    while not live._queue.empty():
        odeslane.append(live._queue.get_nowait())
    assert len(odeslane) == 6
    assert all(chunk == _ticho() for chunk in odeslane[:-1])
    assert odeslane[-1] == _rec()

    # Po řeči jde jen omezený dozvuk (výchozích 700 ms = 35 chunků).
    dozvuk = 0
    for _ in range(100):
        live._mic_callback(_ticho(), 0, None, None)
        while not live._queue.empty():
            assert live._queue.get_nowait() == _ticho()
            dozvuk += 1
    assert dozvuk == 35, "dozvuk pro VAD má být 700 ms, ne víc"

    for _ in range(20):
        live._mic_callback(_ticho(), 0, None, None)

    assert live._queue.empty(), "po dozvuku se ticho už neposílá"


# ------------------------------------------------------------ cena


def test_cost_meter_pocita_cenu_z_usage_metadata():
    meter = CostMeter(
        input_per_min=0.005, output_per_min=0.018, tokens_per_second=32
    )

    first = meter.update(
        types.UsageMetadata(prompt_token_count=9600, response_token_count=1600)
    )

    assert first.input_tokens == 9600
    assert first.output_tokens == 1600
    assert first.usd == pytest.approx(0.040)
    assert "0,040" in first.text()

    second = meter.update(
        types.UsageMetadata(prompt_token_count=19200, response_token_count=3200)
    )

    assert second.usd == pytest.approx(0.080), "cena má růst s dalšími tokeny"
    assert second.usd > first.usd


def test_cost_meter_po_reconnectu_neuskoci_zpet():
    meter = CostMeter(input_per_min=0.005, output_per_min=0.018)
    meter.update(types.UsageMetadata(prompt_token_count=9600, response_token_count=0))

    # Nová session začne čítače od nuly; odhad nesmí klesnout.
    cost = meter.update(
        types.UsageMetadata(prompt_token_count=0, response_token_count=0)
    )

    assert cost.input_tokens == 9600


def test_live_session_posle_cenu_z_usage_metadata():
    udalosti: list[dict] = []
    live = LiveSession(
        Config(), delegate=FakeDelegate(), on_event=udalosti.append, api_key="test"
    )
    message = types.LiveServerMessage(
        usage_metadata=types.UsageMetadata(
            prompt_token_count=9600, response_token_count=1600
        )
    )

    asyncio.run(live._handle_server_message(None, message))

    ceny = [u for u in udalosti if u.get("type") == "live_cost"]
    assert ceny, "usage metadata se má promítnout do události live_cost"
    assert ceny[-1]["usd"] == pytest.approx(0.040)
    assert "0,040" in ceny[-1]["text"]


# ------------------------------------------------------ chyby a fallback


def test_classify_live_error_pozna_klic_a_sit():
    class AuthError(Exception):
        status_code = 401

    class NetworkError(Exception):
        pass

    assert classify_live_error(AuthError("invalid api key")) == "auth"
    assert classify_live_error(NetworkError("connection reset by peer")) == "network"
    assert classify_live_error(ValueError("něco jiného")) == "other"

    assert "API klíč" in friendly_live_error(kind="auth")
    assert "internet" in friendly_live_error(kind="network")


# ------------------------------------------------------------ kontext


def test_conversation_memory_drzi_posledni_kola_a_umele_prehled():
    memory = ConversationMemory(max_turns=3)
    for i in range(5):
        memory.record(f"dotaz {i}", f"odpoved {i}")

    assert len(memory) == 3
    assert memory.turns[0] == ("dotaz 2", "odpoved 2")
    assert "dotaz 2" in memory.context_prompt()
    assert "dotaz 0" not in memory.context_prompt()


def test_turn_complete_ulozi_kolo_do_kontextu():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    content = types.LiveServerContent(
        input_transcription=types.Transcription(text="Ahoj Pilote"),
        output_transcription=types.Transcription(text="Ahoj, jak mohu pomoct?"),
        turn_complete=True,
    )

    asyncio.run(live._handle_server_content(content))

    assert live.memory.turns == [("Ahoj Pilote", "Ahoj, jak mohu pomoct?")]


def test_nova_session_bez_handle_dostane_lokalni_kontext():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    live.memory.record("Chci objednat vlak", "Kam a kdy?")
    session = FakeSession()

    asyncio.run(live._send_context_primer(session))

    assert len(session.content) == 1
    text = session.content[0].parts[0].text
    assert "Chci objednat vlak" in text
    assert "Kam a kdy?" in text


def test_go_away_zachova_handle_a_cekajici_vysledek():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    live._session_handle = "handle-1"
    live._inflight = {"task-1": "fc-1"}
    session = FakeSession()
    live._session = session

    update = types.LiveServerMessage(
        session_resumption_update=types.LiveServerSessionResumptionUpdate(
            new_handle="handle-2", resumable=True
        )
    )
    assert asyncio.run(live._handle_server_message(session, update)) is True
    assert live.session_handle == "handle-2"
    assert live._connect_config().session_resumption.handle == "handle-2"
    # Worker ještě běží, mapování function callu se nesmí ztratit.
    assert live._inflight == {"task-1": "fc-1"}

    go_away = types.LiveServerMessage(go_away=types.LiveServerGoAway())
    assert asyncio.run(live._handle_server_message(session, go_away)) is False
    assert live._go_away is True

    # Worker doběhl během reconnectu. Výsledek čeká, dokud není nová session.
    live._session = None
    loop = asyncio.new_event_loop()
    live._loop = loop
    task = TaskHandle(id="task-1", instruction="x")
    task.result = WorkerResult(ok=True, summary="Hotovo.")
    live._on_worker_done(task)
    loop.run_until_complete(asyncio.sleep(0))
    loop.close()

    assert [r.id for r in live.pending_responses] == ["fc-1"]

    # Nová session je připravená: pending výsledek se pošle znovu.
    nova = FakeSession()
    live._session = nova
    asyncio.run(live._flush_pending(nova))

    assert [r.id for r in nova.responses] == ["fc-1"]
    assert nova.responses[0].response["result"] == "Hotovo."
    assert live.pending_responses == []


def test_reconnect_po_go_away_pouzije_handle_a_doruci_vysledek(monkeypatch):
    """Celý reconnect loop: go_away → nová session s handlem → doručení."""
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    live._inflight = {"task-1": "fc-1", "task-2": "fc-2"}
    hotovo = TaskHandle(id="task-1", instruction="x")
    hotovo.result = WorkerResult(ok=True, summary="Hotovo po reconnectu.")
    druha = ReconnectedSession(live)
    client = FakeGenaiClient(
        [GoingAwaySession(), druha],
        on_connect=lambda count: live._on_worker_done(hotovo) if count == 2 else None,
    )
    monkeypatch.setattr("pilot.live.genai.Client", lambda **_kwargs: client)
    monkeypatch.setattr(LiveSession, "_open_audio", lambda self: None)
    events: list[dict] = []
    live.on_event = events.append

    asyncio.run(live._run())

    assert client.connections == 2
    # První session se otevírá bez handle, druhá už navazuje na nový handle.
    assert client.configs[0].session_resumption.handle is None
    assert client.configs[1].session_resumption.handle == "handle-po-go-away"
    assert [e["resumed"] for e in events if e["type"] == "live_connected"] == [
        False,
        True,
    ]
    # Worker doběhl během reconnectu; výsledek se doručil až nové session.
    assert [r.id for r in druha.responses] == ["fc-1"]
    assert druha.responses[0].response["result"] == "Hotovo po reconnectu."
    # Rozpracovaný úkol zůstal namapovaný i po přepnutí session.
    assert live._inflight == {"task-2": "fc-2"}


def test_dvacetiminutovy_hovor_udrzi_kontext_i_po_go_away():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    session = FakeSession()
    live._session = session

    # 21 minut hovoru, každá minuta jedno dokončené kolo. Po 15. minutě
    # přijde go_away a nová session s resumption handle.
    for minute in range(21):
        live.memory.record(f"téma {minute}", f"odpověď {minute}")
        if minute == 14:
            update = types.LiveServerMessage(
                session_resumption_update=types.LiveServerSessionResumptionUpdate(
                    new_handle="handle-po-15", resumable=True
                )
            )
            asyncio.run(live._handle_server_message(session, update))
            go_away = types.LiveServerMessage(go_away=types.LiveServerGoAway())
            assert asyncio.run(live._handle_server_message(session, go_away)) is False
            assert live._connect_config().session_resumption.handle == "handle-po-15"
            live._go_away = False

    assert len(live.memory) == 21
    prompt = live.memory.context_prompt()
    assert "téma 0" in prompt
    assert "téma 20" in prompt


def test_soubezne_doruceni_posle_vysledek_jen_jednou():
    """Worker doběhne během flush: výsledek se nesmí poslat dvakrát."""
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    session = SlowSession()
    response = live._result_response("fc-1", {"ok": True, "result": "Hotovo."})
    live._remember_pending(response)

    async def scenario():
        await asyncio.gather(
            live._flush_pending(session),
            live._send_response(response, session),
        )

    asyncio.run(scenario())

    assert [r.id for r in session.responses] == ["fc-1"]
    assert live.pending_responses == []


def test_selhany_send_zustane_ve_frone_a_posle_se_pozdeji():
    live = LiveSession(Config(), delegate=FakeDelegate(), api_key="test")
    response = live._result_response("fc-1", {"ok": True, "result": "Hotovo."})

    asyncio.run(live._send_response(response, FailingSession()))

    assert [r.id for r in live.pending_responses] == ["fc-1"]

    nova = FakeSession()
    asyncio.run(live._flush_pending(nova))

    assert [r.id for r in nova.responses] == ["fc-1"]
    assert live.pending_responses == []


# ------------------------------------------------------------ nástroje


def test_delegate_je_necakajici_a_chce_instrukci():
    tool = delegate_tool()

    assert tool.name == "delegate_task"
    assert tool.behavior == types.Behavior.NON_BLOCKING
    assert tool.parameters.required == ["instruction"]
    assert "instruction" in tool.parameters.properties


def test_live_session_umi_odpovedet_na_tool_call():
    cfg = Config()
    delegate = FakeDelegate()
    live = LiveSession(cfg, delegate=delegate, api_key="test")

    call = types.FunctionCall(
        id="fc-1",
        name="delegate_task",
        args={"instruction": "Otevři Discord", "destructive": False},
    )

    asyncio.run(live._handle_tool_call(None, types.LiveServerToolCall(function_calls=[call])))

    assert delegate.started == ["Otevři Discord"]
    assert live._inflight == {delegate.task.id: "fc-1"}


def test_live_session_odmitne_prazdnou_instrukci():
    cfg = Config()
    delegate = FakeDelegate()
    live = LiveSession(cfg, delegate=delegate, api_key="test")
    session = FakeSession()
    live._session = session

    call = types.FunctionCall(id="fc-2", name="delegate_task", args={})
    asyncio.run(live._handle_tool_call(None, types.LiveServerToolCall(function_calls=[call])))

    assert delegate.started == []
    assert session.responses[0].response["ok"] is False


def test_live_session_vysledek_workeru_posle_zpet():
    cfg = Config()
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")

    caught: list[types.FunctionResponse] = []

    async def fake_send(response):
        caught.append(response)

    live._send_response = fake_send
    loop = asyncio.new_event_loop()
    live._loop = loop
    live._inflight = {"t1": "fc-1"}

    task = TaskHandle(id="t1", instruction="x")
    task.result = WorkerResult(ok=True, summary="Hotovo.")
    live._on_worker_done(task)

    loop.run_until_complete(asyncio.sleep(0))
    loop.close()

    assert len(caught) == 1
    assert caught[0].id == "fc-1"
    assert caught[0].response["result"] == "Hotovo."


def test_live_session_vysledek_ma_spravny_tvar():
    cfg = Config()
    live = LiveSession(cfg, delegate=FakeDelegate(), api_key="test")

    response = live._result_response("fc-9", {"ok": True, "result": "Hotovo"})

    assert response.id == "fc-9"
    assert response.name == "delegate_task"
    assert response.response["ok"] is True
    assert response.scheduling == types.FunctionResponseScheduling.WHEN_IDLE


def test_klic_jde_z_env_i_ze_souboru(tmp_path, monkeypatch):
    cfg = replace(Config(), live_api_key_env="VOICE_PILOT_TEST_KEY", live_api_key_file="")

    monkeypatch.delenv("VOICE_PILOT_TEST_KEY", raising=False)
    monkeypatch.delenv("GEMINI_API_KEY", raising=False)
    monkeypatch.delenv("GOOGLE_API_KEY", raising=False)
    monkeypatch.setenv("VOICE_PILOT_TEST_KEY", "z-env")
    assert resolve_api_key(cfg) == "z-env"

    key_file = tmp_path / "gemini.key"
    key_file.write_text("ze-souboru\n", encoding="utf-8")
    cfg = replace(cfg, live_api_key_file=str(key_file))
    assert resolve_api_key(cfg) == "ze-souboru"


def test_preflight_odmitne_chybejici_klic(monkeypatch):
    for jmeno in ("GEMINI_API_KEY", "GOOGLE_API_KEY"):
        monkeypatch.delenv(jmeno, raising=False)
    cfg = replace(Config(), live_api_key_env="", live_api_key_file="")

    ok, detail = preflight(cfg)

    assert ok is False
    assert "klíč" in detail
    assert "aistudio.google.com/apikey" in detail


def test_preflight_prijme_klic_a_model(monkeypatch):
    cfg = replace(
        Config(), live_api_key_env="VOICE_PILOT_PREFLIGHT_KEY", live_api_key_file=""
    )
    monkeypatch.setenv("VOICE_PILOT_PREFLIGHT_KEY", "testovaci-klic")

    ok, detail = preflight(cfg)

    assert ok is True
    assert cfg.live_model in detail
    # Přibalený balíček musí být vidět i v hlášce --live-check.
    assert "google-genai" in detail
    # Klíč se nikdy nesmí dostat do výstupu.
    assert "testovaci-klic" not in detail


# ------------------------------------------------------------- worker


class FakeSnapshot:
    pass


class FakeBrain:
    def __init__(self, plans: list[Plan]):
        self.plans = list(plans)
        self.calls: list[tuple[str, list[str]]] = []

    def next_step(self, goal: str, provedene: list[str], snap) -> Plan:
        self.calls.append((goal, list(provedene)))
        return self.plans.pop(0)


class FakeDelegate:
    def __init__(self):
        self.task = TaskHandle(id="task-1", instruction="x")
        self.started: list[str] = []
        self.cancelled: list[str] = []

    def start(self, instruction, on_done=None):
        self.started.append(instruction)
        return self.task

    def status(self, task_id=None):
        return {"ok": True, "status": "running"}

    def cancel(self, task_id=None):
        self.cancelled.append(task_id or "")
        return True


class FakeSession:
    def __init__(self):
        self.responses: list[types.FunctionResponse] = []
        self.content: list[types.Content] = []

    async def send_tool_response(self, function_responses):
        self.responses.extend(function_responses)

    async def send_client_content(self, turns=None, turn_complete=True):
        self.content.append(turns)


class SlowSession(FakeSession):
    """Odeslání se na jeden krok pozastaví, aby šel simulovat souběh."""

    async def send_tool_response(self, function_responses):
        await asyncio.sleep(0)
        await super().send_tool_response(function_responses)


class FailingSession(FakeSession):
    async def send_tool_response(self, function_responses):
        raise RuntimeError("session spadla")


class FakeLoop:
    """Synchronní náhrada event loopu pro test mikrofonního callbacku."""

    def call_soon_threadsafe(self, callback, *args):
        callback(*args)

    def is_closed(self):
        return False


class GoingAwaySession(FakeSession):
    """První session: pošle nový handle a hned potom `go_away`."""

    async def receive(self):
        yield types.LiveServerMessage(
            session_resumption_update=types.LiveServerSessionResumptionUpdate(
                new_handle="handle-po-go-away", resumable=True
            )
        )
        yield types.LiveServerMessage(go_away=types.LiveServerGoAway())


class ReconnectedSession(FakeSession):
    """Druhá session: nechá doběhnout doručení výsledku, pak ukončí hovor."""

    def __init__(self, live):
        super().__init__()
        self.live = live

    async def receive(self):
        await asyncio.sleep(0.02)
        self.live._stop.set()
        if False:  # async generator
            yield None


class FakeLiveApi:
    def __init__(self, client):
        self._client = client

    def connect(self, model, config):
        return self._client._connect(model, config)


class FakeGenaiClient:
    """Nahrazuje genai.Client: připojení se počítají a config se ukládá."""

    def __init__(self, sessions, on_connect=None):
        self.sessions = list(sessions)
        self.on_connect = on_connect or (lambda _count: None)
        self.configs: list[types.LiveConnectConfig] = []
        self.connections = 0
        self.aio = type("Aio", (), {"live": FakeLiveApi(self)})()

    def _connect(self, _model, config):
        self.connections += 1
        self.configs.append(config)
        session = self.sessions.pop(0)
        self.on_connect(self.connections)
        return _FakeContext(session)


class _FakeContext:
    def __init__(self, session):
        self.session = session

    async def __aenter__(self):
        return self.session

    async def __aexit__(self, *_exc):
        return False


def _wait(task: TaskHandle, timeout: float = 3.0) -> TaskHandle:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if task.result is not None:
            return task
        time.sleep(0.01)
    raise AssertionError("worker nedoběhl")


def _worker(cfg, plans, *, confirmer=None, dangerous=None, executed=None):
    provedene: list[str] = []

    def execute(action, snap):
        provedene.append(action.type)
        return f"provedeno:{action.type}"

    worker = Worker(
        cfg,
        brain_factory=lambda: FakeBrain(plans),
        confirmer=confirmer or (lambda _popis, _nebezpecna: False),
        snapshot=lambda _cfg: FakeSnapshot(),
        release=lambda _snap: None,
        execute=execute,
        describe=lambda _plan, _snap: "popis akce",
        dangerous=dangerous or (lambda _plan, _snap: False),
    )
    return worker, provedene


def test_worker_projde_plan_az_do_hotova():
    cfg = replace(Config(), max_steps=4)
    plans = [
        Plan(actions=[Action(type="click", target=1)]),
        Plan(done=True, say="Otevřeno."),
    ]
    worker, provedene = _worker(cfg, plans)

    task = _wait(worker.start("Otevři Discord"))

    assert task.result is not None
    assert task.result.ok is True
    assert task.result.summary == "Otevřeno."
    assert provedene == ["click"]


def test_worker_provede_jen_jednu_akci_na_krok():
    cfg = replace(Config(), max_steps=4)
    plans = [
        Plan(
            actions=[Action(type="click", target=1), Action(type="click", target=2)],
            done=True,
        ),
        Plan(actions=[Action(type="click", target=2)], done=True, say="Hotovo."),
    ]
    worker, provedene = _worker(cfg, plans)

    task = _wait(worker.start("Dvě kliknutí"))

    assert task.result is not None
    assert task.result.ok is True
    assert provedene == ["click", "click"]


def test_worker_nevrate_akci_bez_potvrzeni_neudela():
    cfg = replace(Config(), max_steps=4)
    plans = [Plan(actions=[Action(type="key", keys="delete")])]
    worker, provedene = _worker(
        cfg,
        plans,
        confirmer=lambda _popis, _nebezpecna: False,
        dangerous=lambda _plan, _snap: True,
    )

    task = _wait(worker.start("Smaž to"))

    assert task.result is not None
    assert task.result.ok is False
    assert task.result.cancelled is True
    assert provedene == []


def test_worker_se_zastavi_po_rozpoctu_kroku():
    cfg = replace(Config(), max_steps=2)
    plans = [
        Plan(actions=[Action(type="click", target=1)]),
        Plan(actions=[Action(type="click", target=2)]),
    ]
    worker, provedene = _worker(cfg, plans)

    task = _wait(worker.start("Něco složitého"))

    assert task.result is not None
    assert task.result.ok is False
    assert len(provedene) == 2


def test_worker_odmitne_druhy_ukol_soucasne():
    cfg = replace(Config(), max_steps=4)
    gate = threading.Event()

    class SlowBrain(FakeBrain):
        def next_step(self, goal, provedene, snap):
            gate.wait(2.0)
            return super().next_step(goal, provedene, snap)

    plans = [Plan(done=True, say="Hotovo.")]
    worker = Worker(
        cfg,
        brain_factory=lambda: SlowBrain(plans),
        confirmer=lambda _popis, _nebezpecna: False,
        snapshot=lambda _cfg: FakeSnapshot(),
        release=lambda _snap: None,
        execute=lambda _action, _snap: "ok",
        describe=lambda _plan, _snap: "popis",
        dangerous=lambda _plan, _snap: False,
    )

    first = worker.start("První")
    with pytest.raises(WorkerBusy):
        worker.start("Druhý")
    gate.set()
    _wait(first)


def test_worker_status_a_cancel():
    cfg = replace(Config(), max_steps=4)
    plans = [Plan(actions=[Action(type="click", target=1)]), Plan(done=True, say="Hotovo.")]
    worker, _ = _worker(cfg, plans)

    task = worker.start("Něco")
    status = worker.status(task.id)
    assert status["ok"] is True
    assert status["task_id"] == task.id

    assert worker.cancel(task.id) is True
    _wait(task)
