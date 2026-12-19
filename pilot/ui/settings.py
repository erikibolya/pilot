"""Nastavení — to, co se dá měnit bez editace config.json."""

from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPushButton,
    QVBoxLayout,
)

from .. import hotkey

JAZYKY = [
    ("Automaticky (podle řeči)", "auto"),
    ("Čeština", "cs"),
    ("English", "en"),
]

# hlasy pro edge-tts, rozdělené podle jazyka
HLASY = {
    "cs": [
        ("Vlasta (žena)", "cs-CZ-VlastaNeural"),
        ("Antonín (muž)", "cs-CZ-AntoninNeural"),
    ],
    "en": [
        ("Aria (žena)", "en-US-AriaNeural"),
        ("Guy (muž)", "en-US-GuyNeural"),
        ("Jenny (žena, příjemnější)", "en-US-JennyNeural"),
    ],
}

MODELS = [
    ("DeepSeek Flash — rychlý", "deepseek-flash"),
    ("DeepSeek V4 Pro — přesnější", "deepseek-v4-pro"),
]

WHISPER_SIZES = [
    ("large-v3 — nejlepší čeština (3 GB)", "large-v3"),
    ("medium — poloviční (1,5 GB)", "medium"),
    ("small — nejrychlejší (0,5 GB)", "small"),
]

ENGINES = [
    ("Automaticky — edge, když vypadne net, přepne na Piper", "auto"),
    ("edge-tts — nejlepší kvalita, potřebuje internet", "edge"),
    ("Piper — lokální a rychlý, robotičtější", "piper"),
]

# --- živý hovor: Gemini Live ---
LIVE_MODELS = [
    "gemini-4-live",
    "gemini-2.5-flash-live",
]

LIVE_VOICES = [
    ("Zephyr (žena)", "Zephyr"),
    ("Puck (muž)", "Puck"),
    ("Charon (muž)", "Charon"),
    ("Kore (žena)", "Kore"),
    ("Fenrir (muž)", "Fenrir"),
    ("Leda (žena)", "Leda"),
    ("Orus (muž)", "Orus"),
    ("Aoede (žena)", "Aoede"),
]

LIVE_LANGUAGES = [
    ("Čeština (cs-CZ)", "cs-CZ"),
    ("English (en-US)", "en-US"),
]

LIVE_KEY_HINT = (
    "Klíč se nikdy neukládá do config.json ani do logu. Buď nastav "
    "proměnnou prostředí, nebo sem vlož cestu k souboru, ve kterém klíč "
    "leží. Samotný klíč do žádného pole nepatří."
)

# Qt klávesa -> náš název
SPECIALNI = {
    Qt.Key.Key_Space: "space",
    Qt.Key.Key_Return: "enter",
    Qt.Key.Key_Enter: "enter",
    Qt.Key.Key_Escape: "esc",
    Qt.Key.Key_Tab: "tab",
    Qt.Key.Key_Backspace: "backspace",
    Qt.Key.Key_Delete: "delete",
    Qt.Key.Key_Up: "up",
    Qt.Key.Key_Down: "down",
    Qt.Key.Key_Left: "left",
    Qt.Key.Key_Right: "right",
    Qt.Key.Key_Home: "home",
    Qt.Key.Key_End: "end",
    Qt.Key.Key_PageUp: "pageup",
    Qt.Key.Key_PageDown: "pagedown",
    Qt.Key.Key_Insert: "insert",
}


class HotkeyEdit(QPushButton):
    """Tlačítko, které po kliknutí zachytí stisknutou kombinaci."""

    def __init__(self, combo: str, parent=None):
        super().__init__(hotkey.popis(combo), parent)
        self.combo = combo
        self._zachytavam = False
        self._puvodni = combo
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.clicked.connect(self._zacni_zachyt)

    def _zacni_zachyt(self) -> None:
        self._zachytavam = True
        self._puvodni = self.combo
        self.setText("stiskni kombinaci…")

    def keyPressEvent(self, event) -> None:  # noqa: N802
        if not self._zachytavam:
            super().keyPressEvent(event)
            return

        if event.key() == Qt.Key.Key_Escape:
            self._zachytavam = False
            self.setText(hotkey.popis(self.combo))
            return

        kombinace = _sestav(event)
        if kombinace is None:
            return  # jen modifikátor, čekáme dál

        self._zachytavam = False

        if not hotkey.je_bezpecna(kombinace):
            self.combo = self._puvodni
            self.setText(f"{hotkey.popis(kombinace)} — potřebuje aspoň modifikátor")
            return

        self.combo = kombinace
        self.setText(hotkey.popis(kombinace))

    def focusOutEvent(self, event) -> None:  # noqa: N802
        if self._zachytavam:
            self._zachytavam = False
            self.setText(hotkey.popis(self.combo))
        super().focusOutEvent(event)


def _sestav(event) -> str | None:
    """Poskládá `ctrl+alt+space` z události Qt."""
    casti: list[str] = []
    mods = event.modifiers()

    if mods & Qt.KeyboardModifier.ControlModifier:
        casti.append("ctrl")
    if mods & Qt.KeyboardModifier.AltModifier:
        casti.append("alt")
    if mods & Qt.KeyboardModifier.ShiftModifier:
        casti.append("shift")
    if mods & Qt.KeyboardModifier.MetaModifier:
        casti.append("win")

    key = event.key()

    if key in SPECIALNI:
        casti.append(SPECIALNI[key])
    elif Qt.Key.Key_F1 <= key <= Qt.Key.Key_F24:
        casti.append(f"f{key - Qt.Key.Key_F1 + 1}")
    elif Qt.Key.Key_A <= key <= Qt.Key.Key_Z:
        casti.append(chr(key).lower())
    elif Qt.Key.Key_0 <= key <= Qt.Key.Key_9:
        casti.append(chr(key))
    else:
        return None

    return "+".join(casti)


class SettingsDialog(QDialog):
    def __init__(self, cfg, parent=None):
        super().__init__(parent)
        self.cfg = cfg
        self.setWindowTitle("Nastavení")
        self.setMinimumWidth(460)

        layout = QVBoxLayout(self)
        layout.setContentsMargins(18, 18, 18, 14)
        layout.setSpacing(12)

        form = QFormLayout()
        form.setSpacing(9)

        self.hotkey = HotkeyEdit(cfg.hotkey)
        self.hotkey.setToolTip(
            "Klávesu drž, dokud mluvíš. Puštěním se nahrávání ukončí."
        )
        form.addRow("Klávesa", self.hotkey)

        self.language = QComboBox()
        for label, value in JAZYKY:
            self.language.addItem(label, value)
        self._select(self.language, cfg.language)
        form.addRow("Jazyk", self.language)

        self.voice = QComboBox()
        self._napln_hlasy(cfg.language)
        self._select(self.voice, cfg.voice)
        form.addRow("Hlas", self.voice)

        self.language.currentIndexChanged.connect(self._zmen_jazyk)

        self.engine = QComboBox()
        for label, value in ENGINES:
            self.engine.addItem(label, value)
        self._select(self.engine, cfg.tts_engine)
        form.addRow("Řeč", self.engine)

        self.engine.currentIndexChanged.connect(self._podle_enginu)

        self.model = QComboBox()
        for label, value in MODELS:
            self.model.addItem(label, value)
        self._select(self.model, cfg.model_id)
        form.addRow("Model", self.model)

        self.whisper = QComboBox()
        for label, value in WHISPER_SIZES:
            self.whisper.addItem(label, value)
        self._select(self.whisper, cfg.whisper_model)
        form.addRow("Přepis řeči", self.whisper)

        layout.addLayout(form)

        note = QLabel("")
        note.setObjectName("Muted")
        note.setWordWrap(True)
        layout.addWidget(note)
        self.note = note
        self._podle_enginu()

        # --- živý hovor ------------------------------------------------
        live_title = QLabel("Živý hovor (Gemini Live)")
        live_title.setObjectName("SectionTitle")
        layout.addWidget(live_title)

        live_form = QFormLayout()
        live_form.setSpacing(9)

        self.live_model = QComboBox()
        self.live_model.setEditable(True)
        for model in LIVE_MODELS:
            self.live_model.addItem(model)
        self._select_text(self.live_model, cfg.live_model)
        live_form.addRow("Model", self.live_model)

        self.live_voice = QComboBox()
        for label, value in LIVE_VOICES:
            self.live_voice.addItem(label, value)
        self._select(self.live_voice, cfg.live_voice)
        live_form.addRow("Hlas", self.live_voice)

        self.live_language = QComboBox()
        for label, value in LIVE_LANGUAGES:
            self.live_language.addItem(label, value)
        self._select(self.live_language, cfg.live_language)
        live_form.addRow("Jazyk", self.live_language)

        self.live_key_env = QLineEdit(cfg.live_api_key_env)
        self.live_key_env.setPlaceholderText("GEMINI_API_KEY")
        live_form.addRow("Env proměnná", self.live_key_env)

        self.live_key_file = QLineEdit(cfg.live_api_key_file)
        self.live_key_file.setPlaceholderText(
            r"např. C:\Users\erik\.config\gemini.key"
        )
        live_form.addRow("Soubor s klíčem", self.live_key_file)

        layout.addLayout(live_form)

        self.live_note = QLabel(LIVE_KEY_HINT)
        self.live_note.setObjectName("Muted")
        self.live_note.setWordWrap(True)
        layout.addWidget(self.live_note)

        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Save | QDialogButtonBox.StandardButton.Cancel
        )
        buttons.accepted.connect(self._save)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def _napln_hlasy(self, jazyk: str) -> None:
        self.voice.blockSignals(True)
        self.voice.clear()
        for label, value in HLASY.get(jazyk, HLASY["cs"]):
            self.voice.addItem(label, value)
        self.voice.blockSignals(False)

    def _zmen_jazyk(self) -> None:
        """Při změně jazyka se nabídnou hlasy, které k němu patří."""
        jazyk = self.language.currentData()
        self._napln_hlasy("cs" if jazyk == "auto" else jazyk)
        self._podle_enginu()

    def _podle_enginu(self) -> None:
        """Hlas jde vybrat jen u edge-tts; Piper má jediný český hlas.

        Dřív šlo přepnout hlas i u Piperu, ale nic to nedělalo — a vypadalo
        to jako rozbitá aplikace.
        """
        piper = self.engine.currentData() == "piper"
        auto = self.language.currentData() == "auto"
        self.voice.setEnabled(not piper and not auto)

        if auto and not piper:
            self.note.setText(
                "Jazyk se pozná z řeči a hlas se vybere podle něj. "
                "Můžeš mluvit česky i anglicky v jednom sezení."
            )
            return
        if piper:
            jazyk = self.language.currentData()
            if jazyk == "en":
                self.note.setText(
                    "Piper má stažený jen český hlas (jirka). Pro angličtinu "
                    "použij edge-tts, nebo si stáhni anglický model."
                )
            else:
                self.note.setText(
                    "Piper má pro češtinu jediný hlas — jirka, mužský. "
                    "Ženský hlas nabízí jen edge-tts."
                )
        else:
            self.note.setText(
                "Jazyk mění přepis řeči, hlas i jazyk odpovědí. Změny se "
                "projeví po restartu aplikace."
            )

    @staticmethod
    def _select(combo: QComboBox, value: str) -> None:
        index = combo.findData(value)
        combo.setCurrentIndex(index if index >= 0 else 0)

    @staticmethod
    def _select_text(combo: QComboBox, value: str) -> None:
        index = combo.findText(value)
        if index >= 0:
            combo.setCurrentIndex(index)
        else:
            combo.setEditText(value)

    def _save(self) -> None:
        live_env = self.live_key_env.text().strip()
        live_file = self.live_key_file.text().strip()

        # Do config.json smí jen název proměnné nebo cesta. Kdyby člověk
        # omylem vložil samotný klíč, neuložíme ho.
        if _vypada_jako_klic(live_env) or _vypada_jako_klic(live_file):
            QMessageBox.warning(
                self,
                "Klíč nepatří do nastavení",
                "Vypadá to, že jsi vložil samotný Gemini klíč. "
                "Do config.json se ukládá jen název proměnné prostředí "
                "nebo cesta k souboru s klíčem. Samotný klíč nech v "
                "proměnné GEMINI_API_KEY nebo v souboru mimo repo.",
            )
            return

        self.cfg.hotkey = self.hotkey.combo
        self.cfg.language = self.language.currentData()
        self.cfg.voice = self.voice.currentData()
        self.cfg.tts_engine = self.engine.currentData()
        self.cfg.model_id = self.model.currentData()
        self.cfg.whisper_model = self.whisper.currentData()

        self.cfg.live_model = self.live_model.currentText().strip() or "gemini-4-live"
        self.cfg.live_voice = self.live_voice.currentData() or "Zephyr"
        self.cfg.live_language = self.live_language.currentData() or "cs-CZ"
        self.cfg.live_api_key_env = live_env or "GEMINI_API_KEY"
        self.cfg.live_api_key_file = live_file

        self.cfg.save()
        self.accept()


def _vypada_jako_klic(text: str) -> bool:
    """Rozpozná vložený Gemini klíč, aby se omylem neuložil do configu."""
    text = (text or "").strip()
    if not text:
        return False
    if text.startswith("AIza"):
        return True
    # klíč bývá dlouhý řetězec bez mezer, lomítek a teček
    if len(text) >= 32 and " " not in text and not any(
        znak in text for znak in ("/", "\\", ".", ":", "=")
    ):
        return True
    return False
