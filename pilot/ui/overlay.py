"""Grafika nad obrazovkou: co zrovna dělám.

Dvě věci:
  * `DictationOverlay` — pruh dole uprostřed, který pulzuje podle hlasu,
    dokud držíš klávesu. Je vidět, že poslouchám.
  * `ControlFrame` — rám kolem obrazovky, který se rozsvítí, když přebírám
    kontrolu nad počítačem. Nedá se přehlédnout a nedá se splést s ničím
    jiným, co na ploše běží.
"""

from __future__ import annotations

import math
import time

from PySide6.QtCore import QPointF, QRectF, Qt, QTimer
from PySide6.QtGui import (
    QColor,
    QCursor,
    QFont,
    QGuiApplication,
    QLinearGradient,
    QPainter,
    QPen,
)
from PySide6.QtWidgets import QWidget

from ..theme import palette

POCET_SLOUPCU = 30


class DictationOverlay(QWidget):
    """Pruh dole uprostřed, který reaguje na hlas."""

    def __init__(self):
        super().__init__(None)
        self.setWindowFlags(
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.WindowTransparentForInput
            | Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating, True)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)

        self.setFixedSize(360, 92)

        self._urovne = [0.0] * POCET_SLOUPCU
        self._ticho = 0
        self._tema = "dark"

        self._timer = QTimer(self)
        self._timer.setInterval(33)  # ~30 fps
        self._timer.timeout.connect(self._tik)

    # ------------------------------------------------------------- ovládání

    def set_theme(self, theme: str) -> None:
        self._tema = theme
        self.update()

    def push_level(self, level: float) -> None:
        """Volá se z audio vlákna — jen uloží hodnotu."""
        self._urovne.append(max(0.0, min(1.0, level)))
        del self._urovne[:-POCET_SLOUPCU]
        self._ticho = 0

    def show_for_cursor(self) -> None:
        screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
        geo = screen.availableGeometry()
        self.move(
            geo.center().x() - self.width() // 2,
            geo.bottom() - self.height() - 40,
        )
        self.show()
        self.raise_()
        self._timer.start()

    def hide_overlay(self) -> None:
        self._timer.stop()
        self.hide()

    # ------------------------------------------------------------- kreslení

    def _tik(self) -> None:
        # bez signálu sloupce postupně klesnou, aby pruh nezůstal zaseknutý
        self._ticho += 1
        if self._ticho > 2:
            self._urovne.append(self._urovne[-1] * 0.85)
            del self._urovne[:-POCET_SLOUPCU]
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        c = palette(self._tema)
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)

        # pozadí
        pozadi = QColor(c["panel2"])
        pozadi.setAlpha(238)
        painter.setBrush(pozadi)
        ram = QPen(QColor(c["border"]), 1)
        painter.setPen(ram)
        painter.drawRoundedRect(QRectF(0.5, 0.5, self.width() - 1, self.height() - 1), 16, 16)

        # štítek
        font = QFont(c["font"], 8)
        font.setBold(True)
        painter.setFont(font)
        painter.setPen(QColor(c["muted"]))
        painter.drawText(
            QRectF(18, 10, self.width() - 36, 16),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            "DIKTUJI",
        )

        # sloupce
        levy = 18.0
        pravy = 18.0
        spodek = self.height() - 16.0
        vrsek = 32.0
        dostupna = self.width() - levy - pravy
        sirka = dostupna / POCET_SLOUPCU
        max_vyska = spodek - vrsek

        for i, uroven in enumerate(self._urovne):
            x = levy + i * sirka
            vyska = max(3.0, uroven * max_vyska)

            svetlost = 0.45 + 0.55 * (i / max(1, POCET_SLOUPCU - 1))
            barva = QColor(c["accent"])
            barva.setAlphaF(max(0.25, min(1.0, svetlost)))

            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(barva)
            painter.drawRoundedRect(
                QRectF(x + 1.5, spodek - vyska, max(2.0, sirka - 3.0), vyska),
                1.5,
                1.5,
            )

        painter.end()


class LiveIndicator(QWidget):
    """Trvale viditelný štítek, dokud běží spojení s Gemini Live.

    Není to jen dekorace: uživatel musí kdykoliv vidět, že mikrofon právě
    posílá zvuk do Google. Štítek zmizí, jakmile se spojení přeruší nebo
    hovor skončí.
    """

    def __init__(self):
        super().__init__(None)
        self.setWindowFlags(
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.WindowTransparentForInput
            | Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating, True)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)

        self.setFixedSize(292, 58)
        self._pripojeno = False
        self._cena = ""
        self._tema = "dark"
        self._faze = 0.0

        self._timer = QTimer(self)
        self._timer.setInterval(50)
        self._timer.timeout.connect(self._tik)

    def set_theme(self, theme: str) -> None:
        self._tema = theme
        self.update()

    def set_connected(self, connected: bool) -> None:
        """Zobrazí štítek jen po navázání spojení, ne už při kliknutí."""
        connected = bool(connected)
        if connected == self._pripojeno:
            return
        self._pripojeno = connected
        if connected:
            self._umisti()
            self.show()
            self.raise_()
            self._timer.start()
        else:
            self._timer.stop()
            self.hide()

    def set_cost(self, text: str) -> None:
        self._cena = (text or "").strip()
        self.update()

    def _umisti(self) -> None:
        screen = (
            QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
        )
        if screen is None:
            return
        geo = screen.availableGeometry()
        self.move(geo.right() - self.width() - 24, geo.top() + 24)

    def _tik(self) -> None:
        self._faze = (self._faze + 0.08) % (2 * math.pi)
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        if not self._pripojeno:
            return
        c = palette(self._tema)
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)

        pozadi = QColor(c["panel2"])
        pozadi.setAlpha(246)
        painter.setBrush(pozadi)
        painter.setPen(QPen(QColor(c["danger"]), 1))
        painter.drawRoundedRect(
            QRectF(0.5, 0.5, self.width() - 1, self.height() - 1), 14, 14
        )

        pulz = 0.65 + 0.35 * math.sin(self._faze)
        stred = QPointF(20, 20)
        halo = QColor(c["danger"])
        halo.setAlphaF(0.18 + 0.25 * pulz)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(halo)
        painter.drawEllipse(stred, 8 + 2 * pulz, 8 + 2 * pulz)
        tecka = QColor(c["danger"])
        tecka.setAlphaF(0.85 + 0.15 * pulz)
        painter.setBrush(tecka)
        painter.drawEllipse(stred, 4.2, 4.2)

        font = QFont(c["font"], 9)
        font.setBold(True)
        painter.setFont(font)
        painter.setPen(QColor(c["text"]))
        painter.drawText(
            QRectF(36, 9, self.width() - 48, 18),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            "LIVE · mikrofon → Google",
        )

        hint = QFont(c["font"], 8)
        painter.setFont(hint)
        painter.setPen(QColor(c["warn"] if self._cena else c["muted"]))
        painter.drawText(
            QRectF(36, 28, self.width() - 48, 16),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            self._cena or "Ticho se neposílá",
        )
        painter.end()


class ControlFrame(QWidget):
    """Rám kolem jedné obrazovky, který hlásí „ovládám počítač“."""

    def __init__(self, screen):
        super().__init__(None)
        # QScreen umí Qt mezitím smazat (změna monitorů) — držíme jen jméno
        self.screen_name = screen.name()

        self.setWindowFlags(
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.WindowTransparentForInput
            | Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating, True)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)

        self._aktivni = False
        self._faze = 0.0
        self._tema = "dark"

        self._timer = QTimer(self)
        self._timer.setInterval(50)
        self._timer.timeout.connect(self._tik)

        self.setGeometry(screen.geometry())

    def _obrazovka(self):
        from PySide6.QtGui import QGuiApplication

        for screen in QGuiApplication.screens():
            try:
                if screen.name() == self.screen_name:
                    return screen
            except RuntimeError:
                continue
        return QGuiApplication.primaryScreen()

    def set_theme(self, theme: str) -> None:
        self._tema = theme
        self.update()

    def set_active(self, aktivni: bool) -> None:
        if aktivni == self._aktivni:
            return
        self._aktivni = aktivni
        if aktivni:
            obrazovka = self._obrazovka()
            if obrazovka is not None:
                self.setGeometry(obrazovka.geometry())
            self.show()
            self.raise_()
            self._timer.start()
        else:
            self._timer.stop()
            self.hide()

    def _tik(self) -> None:
        self._faze = (self._faze + 0.05) % (2 * math.pi)
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        if not self._aktivni:
            return

        c = palette(self._tema)
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)

        sirka, vyska = self.width(), self.height()
        pulz = 0.55 + 0.35 * math.sin(self._faze)

        # ---------- barevný inset shadow po stranách ----------
        barva = QColor("#7c5cff")          # fialovomodrá, čitelná v obou režimech
        hloubka = 170
        sila = 0.34 * (0.75 + 0.25 * pulz)

        def prechod(x0: float, y0: float, x1: float, y1: float) -> QLinearGradient:
            g = QLinearGradient(x0, y0, x1, y1)
            vnitrni = QColor(barva)
            vnitrni.setAlphaF(sila)
            vnejsi = QColor(barva)
            vnejsi.setAlphaF(0.0)
            g.setColorAt(0.0, vnitrni)
            g.setColorAt(1.0, vnejsi)
            return g

        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(prechod(0, 0, 0, hloubka))
        painter.drawRect(QRectF(0, 0, sirka, hloubka))

        painter.setBrush(prechod(0, vyska, 0, vyska - hloubka))
        painter.drawRect(QRectF(0, vyska - hloubka, sirka, hloubka))

        painter.setBrush(prechod(0, 0, hloubka, 0))
        painter.drawRect(QRectF(0, 0, hloubka, vyska))

        painter.setBrush(prechod(sirka, 0, sirka - hloubka, 0))
        painter.drawRect(QRectF(sirka - hloubka, 0, hloubka, vyska))

        # jemná linka po obvodu, ať je okraj čitelný i na světlé ploše
        obrys = QColor(barva)
        obrys.setAlphaF(0.5)
        painter.setBrush(Qt.BrushStyle.NoBrush)
        painter.setPen(QPen(obrys, 2))
        painter.drawRoundedRect(QRectF(3, 3, sirka - 6, vyska - 6), 16, 16)

        # ---------- chip uprostřed ----------
        text = "AI is using your computer"
        font = QFont(c["font"], 10)
        font.setBold(True)
        painter.setFont(font)

        metr = painter.fontMetrics()
        textova = metr.horizontalAdvance(text)

        hint_text = "Přerušit: Ctrl+Alt+Esc"
        hint_font = QFont(c["font"], 8)
        painter.setFont(hint_font)
        hint_sirka = painter.fontMetrics().horizontalAdvance(hint_text)

        chip_w = max(textova + 62, hint_sirka + 56)
        chip_h = 56
        cx = sirka / 2
        cy = vyska * 0.42
        chip = QRectF(cx - chip_w / 2, cy - chip_h / 2, chip_w, chip_h)

        pozadi = QColor(c["panel2"])
        pozadi.setAlpha(244)
        painter.setBrush(pozadi)
        ram = QColor(barva)
        ram.setAlphaF(0.9)
        painter.setPen(QPen(ram, 1))
        painter.drawRoundedRect(chip, 16, 16)

        # pulzující tečka u hlavního textu
        stred = QPointF(chip.left() + 23, chip.top() + 20)
        halo = QColor(barva)
        halo.setAlphaF(0.22 + 0.28 * pulz)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(halo)
        painter.drawEllipse(stred, 9 + 3 * pulz, 9 + 3 * pulz)

        plna = QColor(barva)
        plna.setAlphaF(0.85 + 0.15 * pulz)
        painter.setBrush(plna)
        painter.drawEllipse(stred, 4.5, 4.5)

        painter.setFont(font)
        painter.setPen(QColor(c["text"]))
        painter.drawText(
            QRectF(chip.left() + 40, chip.top() + 8, chip_w - 48, 24),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            text,
        )

        # nápověda JE UVNITŘ chipu — na světlé stránce by šedý text na ploše zmizel
        painter.setFont(hint_font)
        hinta = QColor(c["muted"])
        hinta.setAlphaF(0.95)
        painter.setPen(hinta)
        painter.drawText(
            QRectF(chip.left() + 40, chip.top() + 31, chip_w - 48, 18),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            hint_text,
        )

        painter.end()


class Overlays:
    """Drží všechny překryvy a stará se o jejich stav."""

    # aby krátká akce neblikla a nezmizela dřív, než ji člověk zaregistruje
    MINIMUM_VIDITELNE = 1.2

    def __init__(self):
        self.diktovani = DictationOverlay()
        self.zivy = LiveIndicator()
        self.ramy = [ControlFrame(s) for s in QGuiApplication.screens()]
        self._tema = "dark"
        self._zapnuto_v = 0.0
        self._ceka_na_schovani: QTimer | None = None

    def set_theme(self, theme: str) -> None:
        self._tema = theme
        self.diktovani.set_theme(theme)
        self.zivy.set_theme(theme)
        for ram in self.ramy:
            ram.set_theme(theme)

    def begin_dictation(self) -> None:
        self.diktovani.show_for_cursor()

    def end_dictation(self) -> None:
        self.diktovani.hide_overlay()

    def level(self, hodnota: float) -> None:
        self.diktovani.push_level(hodnota)

    def live_indicator(self, connected: bool) -> None:
        self.zivy.set_connected(connected)

    def live_cost(self, text: str) -> None:
        self.zivy.set_cost(text)

    def show_control(self, aktivni: bool) -> None:
        if aktivni:
            self._zapnuto_v = time.monotonic()
            if self._ceka_na_schovani is not None:
                self._ceka_na_schovani.stop()
                self._ceka_na_schovani = None
            self._zobraz(True)
            return

        zbyva = self.MINIMUM_VIDITELNE - (time.monotonic() - self._zapnuto_v)
        if zbyva > 0:
            if self._ceka_na_schovani is None:
                self._ceka_na_schovani = QTimer()
                self._ceka_na_schovani.setSingleShot(True)
                self._ceka_na_schovani.timeout.connect(
                    lambda: (self._zobraz(False), setattr(self, "_ceka_na_schovani", None))
                )
            self._ceka_na_schovani.start(int(zbyva * 1000))
            return

        self._zobraz(False)

    def _zobraz(self, aktivni: bool) -> None:
        # obrazovky se mohly mezitím změnit (připojení monitoru)
        if len(self.ramy) != len(QGuiApplication.screens()):
            for ram in self.ramy:
                ram.close()
            self.ramy = [ControlFrame(s) for s in QGuiApplication.screens()]
            for ram in self.ramy:
                ram.set_theme(self._tema)

        for ram in self.ramy:
            ram.set_active(aktivni)
