"""Worker: skutečné ovládání počítače pro živý hlasový režim.

Hlasový model (Gemini Live) jen mluví a rozhoduje, *co* má vzniknout.
Tady běží starý dobrý `Brain` + `actions` loop, který se dívá na obrazovku,
kliká, píše a ptá se na potvrzení u nevratných věcí.

Worker záměrně vrací jen krátký výsledek. Hlasová vrstva ho přečte nahlas;
nemá vidět celý interní průběh.
"""

from __future__ import annotations

import threading
import time
import uuid
from dataclasses import dataclass, field
from typing import Callable

from . import actions, eyes
from .actions import Plan
from .brain import Brain


class WorkerError(RuntimeError):
    pass


class WorkerBusy(WorkerError):
    """Už běží jiný úkol. Hlasový model to má říct a nechat ho dokončit."""


@dataclass
class WorkerResult:
    ok: bool
    summary: str
    steps: list[str] = field(default_factory=list)
    cancelled: bool = False


@dataclass
class TaskHandle:
    id: str
    instruction: str
    status: str = "running"  # running | waiting_confirmation | done | cancelled | failed
    step: int = 0
    detail: str = ""
    result: WorkerResult | None = None
    cancelled: bool = False
    _cancel: threading.Event = field(default_factory=threading.Event, repr=False)


class Worker:
    """Jeden úkol = jeden `Brain.next_step` loop v samostatném vlákně.

    Závislosti jdou podstrčit, aby šel loop testovat bez skutečné plochy
    a bez OpenCode.
    """

    def __init__(
        self,
        cfg,
        brain_factory: Callable[[], Brain] | None = None,
        on_event: Callable[[dict], None] | None = None,
        confirmer: Callable[[str, bool], bool] | None = None,
        snapshot: Callable | None = None,
        release: Callable | None = None,
        execute: Callable | None = None,
        describe: Callable | None = None,
        dangerous: Callable | None = None,
    ):
        self.cfg = cfg
        self.brain_factory = brain_factory or (lambda: Brain(cfg))
        self.on_event = on_event or (lambda _payload: None)
        # Bez obsluhy se nevratná akce nikdy neprovede.
        self.confirmer = confirmer or (lambda _popis, _nebezpecna: False)
        self.snapshot = snapshot or eyes.snapshot
        self.release = release or eyes.release
        self.execute = execute or actions.execute
        self.describe = describe or actions.describe
        self.dangerous = dangerous or actions.je_nebezpecny

        self._lock = threading.Lock()
        self._active: TaskHandle | None = None
        self._last: TaskHandle | None = None
        self._threads_lock = threading.Lock()
        self._threads: set[threading.Thread] = set()

    # ------------------------------------------------------------- API

    @property
    def active_threads(self) -> int:
        """Kolik vláken workeru ještě běží (pro úklid a testy)."""
        with self._threads_lock:
            return len(self._threads)

    def start(
        self,
        instruction: str,
        on_done: Callable[[TaskHandle], None] | None = None,
    ) -> TaskHandle:
        instruction = (instruction or "").strip()
        if not instruction:
            raise WorkerError("úkol nemá instrukci")

        with self._lock:
            if self._active is not None:
                raise WorkerBusy("ještě dokončuji předchozí úkol")
            task = TaskHandle(id=uuid.uuid4().hex[:8], instruction=instruction)
            self._active = task
            self._last = task

        thread = threading.Thread(
            target=self._run_thread,
            args=(task, on_done),
            daemon=True,
            name=f"worker-{task.id}",
        )
        with self._threads_lock:
            self._threads.add(thread)
        thread.start()
        return task

    def status(self, task_id: str | None = None) -> dict:
        with self._lock:
            task = self._last if task_id is None else self._find(task_id)
        if task is None:
            return {"ok": False, "error": "úkol neexistuje"}
        return {
            "ok": True,
            "task_id": task.id,
            "status": task.status,
            "step": task.step,
            "detail": task.detail,
            "instruction": task.instruction,
        }

    def cancel(self, task_id: str | None = None) -> bool:
        with self._lock:
            task = self._last if task_id is None else self._find(task_id)
        if task is None:
            return False
        task.cancelled = True
        task._cancel.set()
        if task.status in ("running", "waiting_confirmation"):
            task.status = "cancelled"
        self._emit(task, "cancelled", "Ruším…")
        return True

    def shutdown(self, timeout: float = 5.0) -> None:
        """Zruší běžící úkol a počká, až jeho vlákno skončí.

        Worker nemá žádný trvalý loop — vlákno vzniká pro jeden úkol. Po
        ukončení živého hovoru ale nesmí zůstat viset, takže ho tady
        zastavíme a připojíme se k němu. Když se akce zasekne v cizí
        knihovně, vlákno je daemon a proces stejně nezdrží.
        """
        with self._lock:
            task = self._active
        if task is not None:
            self.cancel(task.id)

        deadline = time.monotonic() + max(0.0, timeout)
        while True:
            with self._threads_lock:
                threads = [t for t in self._threads if t.is_alive()]
            if not threads:
                return
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            for thread in threads:
                thread.join(timeout=remaining)

    # ---------------------------------------------------------- vnitřek

    def _find(self, task_id: str) -> TaskHandle | None:
        if self._active is not None and self._active.id == task_id:
            return self._active
        if self._last is not None and self._last.id == task_id:
            return self._last
        return None

    def _run_thread(
        self, task: TaskHandle, on_done: Callable[[TaskHandle], None] | None
    ) -> None:
        """Obalí úkol tak, aby vlákno vždy zmizelo ze seznamu."""
        try:
            self._run(task, on_done)
        finally:
            with self._threads_lock:
                self._threads.discard(threading.current_thread())

    def _run(self, task: TaskHandle, on_done: Callable[[TaskHandle], None] | None) -> None:
        brain = self.brain_factory()
        provedene: list[str] = []
        summary = ""
        ok = False
        snap = None

        try:
            snap = self.snapshot(self.cfg)

            for krok in range(1, self.cfg.max_steps + 1):
                if task._cancel.is_set():
                    task.status = "cancelled"
                    task.cancelled = True
                    summary = "Zrušeno."
                    break

                task.step = krok
                self._emit(task, "running", f"krok {krok}")

                plan: Plan = brain.next_step(task.instruction, provedene, snap)

                if task._cancel.is_set():
                    task.status = "cancelled"
                    task.cancelled = True
                    summary = "Zrušeno."
                    break

                if plan.error:
                    task.status = "failed"
                    task.detail = plan.error
                    summary = f"Plán neprošel: {plan.error}"
                    break

                if plan.done and not plan.actions:
                    task.status = "done"
                    ok = True
                    summary = plan.say or "Hotovo."
                    break

                if not plan.actions:
                    task.status = "failed"
                    task.detail = "model nevrátil žádnou akci"
                    summary = "Nevím, co dál."
                    break

                popis = self.describe(plan, snap)
                nebezpecna = self.dangerous(plan, snap)

                if nebezpecna:
                    task.status = "waiting_confirmation"
                    task.detail = popis
                    self._emit(task, "waiting_confirmation", popis)
                    if not self.confirmer(popis, True):
                        task.status = "cancelled"
                        task.cancelled = True
                        summary = "Zrušeno."
                        break
                    if task._cancel.is_set():
                        task.status = "cancelled"
                        task.cancelled = True
                        summary = "Zrušeno."
                        break
                    task.status = "running"

                # Jeden krok = jedna akce. Je to pomalejší než dávka, ale
                # obrazovka se mezi rozhodnutím a kliknutím může změnit;
                # další akci vždy znovu naplánujeme nad čerstvým snímkem.
                akce = plan.actions[0]
                if task._cancel.is_set():
                    break
                try:
                    vysledek = self.execute(akce, snap)
                    provedene.append(vysledek)
                except Exception as exc:
                    task.status = "failed"
                    task.detail = str(exc)
                    summary = f"Akce selhala: {exc}"
                    break

                if task.status == "failed" or task._cancel.is_set():
                    break

                # "done" věříme jen tehdy, když model neposlal víc akcí.
                # Když jich poslal víc, první jsme provedli a zbytek
                # dostane prostor v dalším kole nad novým snímkem.
                if plan.done and len(plan.actions) == 1:
                    task.status = "done"
                    ok = True
                    summary = plan.say or "Hotovo."
                    break

                self.release(snap)
                snap = None
                if krok >= self.cfg.max_steps:
                    task.status = "failed"
                    task.detail = f"vyčerpán rozpočet {self.cfg.max_steps} kroků"
                    summary = "Nestihl jsem to dokončit."
                    break
                snap = self.snapshot(self.cfg)

            else:
                task.status = "failed"
                task.detail = f"vyčerpán rozpočet {self.cfg.max_steps} kroků"
                summary = "Nestihl jsem to dokončit."

        except Exception as exc:
            task.status = "failed"
            task.detail = str(exc)
            summary = f"Worker selhal: {exc}"
        finally:
            if snap is not None:
                try:
                    self.release(snap)
                except Exception:
                    pass

            if task.cancelled:
                task.status = "cancelled"

            task.result = WorkerResult(
                ok=ok,
                summary=summary or task.detail or "Nepovedlo se.",
                steps=provedene,
                cancelled=task.cancelled,
            )
            with self._lock:
                if self._active is task:
                    self._active = None
            self._emit(task, task.status, task.result.summary, ok=ok)
            if on_done is not None:
                try:
                    on_done(task)
                except Exception:
                    pass

    def _emit(self, task: TaskHandle, status: str, detail: str, ok: bool = False) -> None:
        try:
            self.on_event(
                {
                    "type": "worker",
                    "task_id": task.id,
                    "status": status,
                    "step": task.step,
                    "detail": detail,
                    "ok": ok,
                }
            )
        except Exception:
            pass
