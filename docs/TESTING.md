# Testovací inventář

Každá funkce, kterou uživatel pozná, má tady řádek a test, který ji projde
skutečnou cestou — ne jen zavoláním vnitřní funkce.

Puštění: `.venv\Scripts\python.exe -m pytest -q`
Rychlé (bez modelu a sítě): `.venv\Scripts\python.exe -m pytest -q -m "not slow"`

## Funkce → test

| Funkce (co uživatel pozná) | Test | Poznámka |
|---|---|---|
| Nastavení se uloží a přečte | `test_config_se_ulozi_a_nacte` | `config.json` |
| Neznámý klíč v configu neshodí start | `test_neznamy_klic_v_configu_neshodi_nacteni` | dopředná kompatibilita |
| Asistent pozná aktivní okno | `test_snapshot_precte_aktivni_okno` | UI Automation |
| Prvky mají použitelnou geometrii | `test_prvky_maji_rozumnou_geometrii` | regrese: prázdné názvy |
| Popis obrazovky obsahuje název okna | `test_render_obsahuje_nazev_okna` | to, co jde do modelu |
| Prvek jde najít podle čísla | `test_by_index_najde_prvek` | základ pro klikání |
| Screenshot se uloží | `test_screenshot_se_ulozi` | PNG > 10 kB |
| Hlas vyrobí zvuk | `test_edge_vyrobi_zvuk` | edge-tts |
| **Přehrání zvládne cestu s diakritikou** | `test_prehravac_zvlada_cestu_s_diakritikou` | regrese: `Výchozí projekt` v cestě |
| Whisper přepíše češtinu | `test_whisper_prepise_cestinu` | TTS→STT, shoda ≥ 80 % |
| Ticho se zahodí | `test_ticho_se_zahodi` | prázdná nahrávka |
| Ořez ticha na okrajích | `test_trim_silence_orizne_okraje` | jednotka |
| Srovnání hlasitosti z tichého mikrofonu | `test_normalize_srovna_tichy_mikrofon` | jednotka |
| Srovnání hlasitosti nerozbije ticho | `test_normalize_nedela_nic_s_tisem` | jednotka |
| Rozdělení odpovědi na věty | `test_rozdeleni_na_vety` | pipelining hlasu |
| Krátká odpověď zůstane celá | `test_kratka_odpoved_zustane_cela` | |
| Dlouhá věta se dělí u čárky | `test_dlouha_veta_se_rozdeli_u_carky` | |
| Části neztratí slova | `test_casti_neztrati_slova` | |
| **Hlas mluví dřív, než je celý hotový** | `test_hlas_zacne_mluvit_driv_nez_je_cely_hotovy` | regrese odezvy |
| Piper vyrobí zvuk | `test_piper_vyrobi_zvuk` | 63 MB model, offline |
| Rozpoznání diakritiky v cestě | `test_je_ascii_rozpozna_diakritiku` | jednotka |
| **Data pro výslovnost leží na ASCII cestě** | `test_espeak_data_lezi_na_ceste_bez_diakritiky` | regrese: `espeak-ng` je C knihovna |
| Model odpoví česky | `test_model_odpovi_cesky` | OpenCode API |

| Funkce | Test | Poznámka |
|---|---|---|
| Parsování kombinace | `test_parsovani_kombinace` | `ctrl+alt+space`, `F9` |
| Prázdná kombinace selže | `test_prazdna_kombinace_selze` | |
| **Samotné písmeno se nepovolí** | `test_samotne_pismeno_by_se_spoustelo_psanim` | spouštělo by se psaním |
| Funkční a speciální klávesy projdou | `test_funkcni_a_specialni_klavesy_jsou_v_poradku` | `f9`, `space`, `ctrl+a` |
| Popis pro rozhraní | `test_popis_pro_cteni` | `Ctrl+Alt+Space` |
| **Držení spustí až po celé kombinaci** | `test_drzeni_spusti_az_po_cele_kombinaci` | push-to-talk |
| Puštění ukončí | `test_pusteni_ukonci` | |
| Puštění jiné klávesy neukončí | `test_pusteni_jine_klavesy_neukonci` | |
| **Injektovaná klávesa se ignoruje** | `test_injektovana_klavesa_se_ignoruje` | cizí aplikace nespustí nahrávání |
| Bez modifikátoru stačí jedna klávesa | `test_bez_modifikatoru_staci_jedna_klavesa` | `f9` |
| Rychlé druhé stisknutí se potlačí | `test_rychle_druhe_stisknuti_se_potlaci` | |

## Milník 2 — akce

| Funkce | Test | Poznámka |
|---|---|---|
| Odpověď bez JSON je čistá řeč | `test_odpoved_bez_jsonu_je_cista_rec` | fallback |
| JSON i v markdown bloku | `test_json_se_rozpozna_i_v_markdown_bloku` | model to občas zabalí |
| **Neznámá akce zruší celý plán** | `test_neznama_akce_zrusi_cely_plan` | částečné provedení je horší |
| Kliknutí bez cíle zruší plán | `test_kliknuti_bez_cile_zrusi_plan` | |
| Příliš mnoho akcí se odmítne | `test_prilis_mnoho_akci_se_odmitne` | limit 8 |
| Psaní potřebuje text | `test_psani_potrebuje_text` | |
| Popis akce je česky a jmenuje prvek | `test_popis_je_cesky_a_obsahuje_nazev_prvku` | jde do hlasu |
| Akce mimo obrazovku se označí | `test_popis_oznaci_akci_ktera_neni_na_obrazovce` | |
| Nebezpečná slova | `test_nebezpecna_slova_se_poznaji` | 5 případů |
| Nebezpečný název tlačítka | `test_nebezpecny_nazev_prvku_se_pozna` | „Smazat“ |
| **Akce se bez potvrzení neprovedou** | `test_nebezpecna_akce_se_bez_potvrzeni_neprovede` | klíčová záruka pro nevratné |
| Běžná akce se provede bez ptání | `test_bezna_akce_se_provede_bez_ptani` | neotravovat u každého kliknutí |
| Nevratná akce po potvrzení | `test_nebezpecna_akce_se_po_potvrzeni_provede` | |
| Nevratná akce se označí | `test_nebezpecna_akce_se_oznaci` | |
| Chybný plán se neprovede ani nezeptá | `test_chybny_plan_se_neprovede` | |
| Klik na neexistující prvek selže | `test_klik_na_neexistujici_prvek_selze` | |
| **Posunutý prvek se neklikne naslepo** | `test_posunuty_prvek_se_neklikne_naslepo` | souřadnicová pojistka |
| **Posunutý prvek se neklikne ani přes UIA** | `test_klik_odmitne_posunuty_prvek_jeste_pred_clickem` | kontrola před `Click()` |
| Scroll nejdřív najede na prvek | `test_scroll_nejdriv_prejede_na_prvek` | kolečko patří prvku, ne kurzoru |
| DPI awareness se zapne bez chyby | `test_dpi_zapnuti_nespadne` | jinak klik sedne vedle na 125 % |
| **Klik použije Invoke pattern, ne myš** | `test_klik_pouzije_invoke_pattern_misto_mysi` | spolehlivější než souřadnice |
| Psaní použije Value pattern | `test_psani_pouzije_value_pattern` | bez fokusu a klávesnice |
| Read-only pole píše klávesnicí | `test_readonly_pole_pise_klavesnici` | fallback |
| Celé kolo: otázka → odpověď → hlas | `test_cely_kolo_od_otazky_k_odpovedi` | `Engine` se skutečným modelem |
| Kolo se po dokončení uklidí | `test_kolo_se_uklidí_po_dokonceni` | stav `idle`, `is_busy` |
| Porovnání verzí | `test_porovnani_verzi` | 7 případů, včetně `v0.10.0 > 0.9.0` |
| Parsování verze | `test_verze_se_parsuji_spravne` | `v`, `-dev`, nesmysl |
| Kontrola aktualizací nespadne bez sítě | `test_kontrola_aktualizaci_nezhavari_bez_site` | simulovaná chyba sítě |
| Okno se postaví a reaguje na události | `test_okno_se_postavi_a_umi_stav` | stav, přepis, historie, odpověď |
| Přepnutí tématu | `test_okno_prepne_tema` | tmavé/světlé tokeny |
| **Každý UI modul jde importovat** | `test_modul_jde_importovat` | regrese: syntax error v `tray.py` prošel testy |
| Kontrola mozku při startu | `test_preflight_najde_bezici_opencode` | `/api/info` |
| Srozumitelná hláška, když služba neběží | `test_preflight_hlasi_kdyz_sluzba_nebezi` | distribuce |
| Srozumitelná hláška, když chybí přihlášení | `test_preflight_hlasi_chybejici_prihlaseni` | distribuce |
| **Celé kolo: otázka → odpověď** | `test_cely_kolo_od_otazky_k_odpovedi` | `Pilot.handle` se skutečným modelem |
| Paměť předchozí věty | `test_pilot_si_pamatuje_predchozi_vetu` | historie v promptu |

## Co testy záměrně nepokrývají

- **Stisk F9.** Nedá se zautomatizovat: pynput v `GlobalHotKeys` ignoruje
  syntetické klávesy (`if not injected`), aby cizí aplikace nemohly spustit
  tvůj hotkey. To je správně, ale znamená to, že klávesu musí zmáčknout
  člověk. Zbytek řetězu pokrývá `live_check.py`.
- **Skutečný mikrofon.** `live_check.py` ho nahraje a přepíše, ale potřebuje,
  aby někdo mluvil.
- **Kvalita české výslovnosti.** Subjektivní, ověřuje se poslechem
  (`run.py --say "..."`).

## Živá kontrola

```bash
.venv\Scripts\python.exe live_check.py --seconds 5
```

Projde mikrofon → Whisper → UI Automation → model → reproduktory a vypíše
čas každého kroku. Můžeš mluvit, nebo poslat ticho přes `--ticho`.

## Ruční kontrolní seznam před používáním

1. `run.py --devices` — mikrofon je v seznamu a je označený `*`.
2. `run.py --mic` — přepis odpovídá tomu, co jsi řekl.
3. `run.py --say "test"` — ozve se český hlas.
4. `run.py --look` — popis sedí na to, co máš na obrazovce.
5. `run.py` — F9 nahraje, F9 odešle, odpověď se ozve.

## Diktovací režim (přepínač)

| Funkce | Test | Poznámka |
|---|---|---|
| **Přepínač zapne a vypne jedním stiskem** | `test_prepinac_zapne_a_vypne_jednim_stisknutim` | F9 = režim, ne nahrávka |
| Puštění klávesy nic nedělá | `test_prepinac_neresi_pusteni` | |
| Injektovaná klávesa se ignoruje | `test_prepinac_ignoruje_injektovane` | i v přepínači |

## Co testy záměrně nepokrývají (diktování)

- **Dělení vět tichem.** Potřebuje skutečný mikrofon a řeč. Ověřuje se ručně:
  zapnout F9, mluvit dvě věty s pauzou, sledovat, že přijdou dvě kola.
- **Latence mezi větou a akcí.** Závisí na Whisperu a modelu; měří se v `gui.log`
  v řádku `kolo: přepis … · model … · první zvuk …`.

## Živý hovor (Gemini 4 Live + worker)

| Funkce | Test | Poznámka |
|---|---|---|
| Výchozí nastavení živého režimu | `test_live_defaults_sedí` | `voice_mode=dictation`, model a jazyk |
| Přepis se neslévá ani nezdvojuje | `test_append_transcript_umi_kousky_i_celou_vetu` | kousky i celá rostoucí věta |
| Connect config má hlas, jazyk a tři nástroje | `test_connect_config_ma_hlasy_a_nastroje` | audio, `cs-CZ`, thinking MINIMAL |
| `delegate_task` je NON_BLOCKING a chce instrukci | `test_delegate_je_necakajici_a_chce_instrukci` | vysoké rozhraní pro hlas |
| Tool call předá instrukci workeru | `test_live_session_umi_odpovedet_na_tool_call` | mapování function call → task |
| Prázdná instrukce se odmítne | `test_live_session_odmitne_prazdnou_instrukci` | model nedostane prázdný úkol |
| Výsledek workeru se pošle zpět | `test_live_session_vysledek_workeru_posle_zpet` | asynchronní FunctionResponse |
| Výsledek má správný tvar a scheduling | `test_live_session_vysledek_ma_spravny_tvar` | `WHEN_IDLE` |
| Klíč jde z env i ze souboru | `test_klic_jde_z_env_i_ze_souboru` | soubor má přednost |
| Worker projde plán až do hotova | `test_worker_projde_plan_az_do_hotova` | `Brain.next_step` loop |
| Worker provede jen jednu akci na krok | `test_worker_provede_jen_jednu_akci_na_krok` | bezpečí při změně obrazovky |
| **Nevratná akce bez potvrzení se neprovede** | `test_worker_nevrate_akci_bez_potvrzeni_neudela` | klíčová záruka |
| Worker se zastaví po rozpočtu kroků | `test_worker_se_zastavi_po_rozpoctu_kroku` | `max_steps` |
| Worker odmítne druhý úkol současně | `test_worker_odmitne_druhy_ukol_soucasne` | `busy` |
| Status a zrušení úkolu | `test_worker_status_a_cancel` | `get_task_status` / `cancel_task` |
| **Playback gating ztlumí mikrofon během přehrávání** | `test_echo_guard_behem_prehravani_ztlumi_mikrofon` | echo z reproduktorů |
| Sluchátka v režimu `off` nechají barge-in | `test_echo_guard_off_nezastavi_barge_in` | regrese sluchátek |
| `auto` pozná sluchátka podle zařízení | `test_echo_rezim_auto_pozna_sluchatka` | reproduktory vs. headset |
| Gate jde vypnout v configu | `test_echo_rezim_jde_vypnout_v_configu` | `live_echo_suppression=off` |
| Session použije gate i pro skutečný mikrofon | `test_prehravani_zavre_mikrofon_i_v_session` | mikrofonní callback |
| Mikrofonní callback během přehrávání nepošle nic | `test_mic_callback_behem_prehravani_neposle_ticho` | soukromí i cena |
| **Ticho se do Gemini neposílá, řeč má pre-roll** | `test_mic_gate_ticho_neposila_a_pred_rec_drzi_preroll` | lokální VAD |
| **Po řeči jde omezený dozvuk pro serverový VAD** | `test_mic_gate_posle_omezeny_dozvuk_po_reci_a_pak_mlci` | regrese: jinak model neuzavře tah |
| Dozvuk pokryje `silence_duration_ms` | `test_mic_gate_dozvuk_je_dost_dlouhy_pro_serverovy_vad` | 700 ms vs. 500 ms |
| Dozvuk se obnoví další řečí | `test_mic_gate_dozvuk_se_obnovi_pri_dalsi_reci` | krátká pauza uprostřed věty |
| Reset zahodí rozpracovaný dozvuk | `test_mic_gate_reset_zahodi_rozpracovany_dozvuk` | po přehrávání/odpojení |
| VAD jde vypnout v configu | `test_mic_gate_jde_vypnout` | `live_mic_gate` |
| **Nečinný mikrofon neposílá žádný chunk** | `test_session_behem_ticha_neposle_zadny_chunk` | skutečná cesta mikrofonu + dozvuk |
| Odhad ceny z `usage_metadata` | `test_cost_meter_pocita_cenu_z_usage_metadata` | vstup i výstup |
| Odhad po reconnectu neklesne | `test_cost_meter_po_reconnectu_neuskoci_zpet` | nová session |
| Session pošle událost s cenou | `test_live_session_posle_cenu_z_usage_metadata` | `live_cost` |
| Chyba klíče/sítě se pozná a hlásí česky | `test_classify_live_error_pozna_klic_a_sit` | `auth` / `network` |
| Auth chyba při startu přepne na diktování | `test_start_s_neplatnym_klicem_prepne_na_diktovani` | fallback |
| **Síťový výpadek přepne na diktování** | `test_network_fatal_prepne_na_diktovani` | fallback s hláškou |
| Indikátor LIVE svítí jen při připojení | `test_okno_ukaze_live_indikator_jen_pri_pripojeni_a_cenu` | okno + cena |
| Overlay indikátor zmizí po odpojení | `test_overlay_indikator_sviti_jen_pri_pripojeni` | trvalý štítek |
| Kontext drží poslední kola | `test_conversation_memory_drzi_posledni_kola_a_umele_prehled` | `ConversationMemory` |
| Dokončené kolo se uloží do kontextu | `test_turn_complete_ulozi_kolo_do_kontextu` | reconnect fallback |
| Nová session bez handle dostane přehled | `test_nova_session_bez_handle_dostane_lokalni_kontext` | lokální kontext |
| **`go_away` zachová handle a čekající výsledek** | `test_go_away_zachova_handle_a_cekajici_vysledek` | reconnect + pending FunctionResponse |
| **Reconnect loop naváže handlem a doručí výsledek** | `test_reconnect_po_go_away_pouzije_handle_a_doruci_vysledek` | dvě připojení, mapování úkolů |
| Souběžné doručení po reconnectu pošle výsledek jednou | `test_soubezne_doruceni_posle_vysledek_jen_jednou` | deduplikace pending |
| Selhané doručení zůstane ve frontě | `test_selhany_send_zustane_ve_frone_a_posle_se_pozdeji` | retry při nové session |
| **20+ minutový hovor udrží kontext** | `test_dvacetiminutovy_hovor_udrzi_kontext_i_po_go_away` | handle po 15. minutě |
| **Preflight odmítne chybějící klíč** | `test_preflight_odmitne_chybejici_klic` | hláška, ne traceback |
| Preflight přijme klíč a hlásí verzi `google-genai` | `test_preflight_prijme_klic_a_model` | `--live-check` |

Skutečné připojení k Gemini, mikrofon a český hlas se ověřují ručně:

```bash
.venv\Scripts\python.exe run.py --live-check
.venv\Scripts\python.exe run.py --live
```

## Co testy záměrně nepokrývají (živý hovor)

- **Latence prvního zvuku.** Měří se poslechem a v logu; závisí na síti
  a na tom, jak rychle Google odpoví.
- **Barge-in na reproduktorech.** Echo gate mikrofon během přehrávání
  záměrně zavírá; ověřuje se sluchátky s `live_echo_suppression: "off"`.
- **Skutečná akustická ozvěna.** Gating je automaticky testovaný
  s falešnými hodinami; reálné zpoždění reproduktorů se ladí poslechem
  a `live_echo_guard_ms`.
- **Skutečný 15minutový `go_away`.** Test simuluje zprávy; živé
  připojení a přepnutí handle se ověřuje delším hovorem přes `run.py --live`.

## Instalátor a čistý Windows

Instalátor musí fungovat bez systémového Pythonu a bez internetu, a to
včetně živého hovoru. Automatické testy hlídají zapojení souborů; skutečnou
instalaci ověřuje release workflow a ruční seznam v [RELEASE.md](RELEASE.md).

| Funkce | Test | Poznámka |
|---|---|---|
| `requirements.txt` obsahuje `google-genai` | `test_pozadavky_obsahuji_google_genai` | zdroj pravdy pro kola |
| vendor skript stáhne i přenosové závislosti | `test_vendor_deps_kontroluje_google_genai` | `google_auth`, `websockets`, … |
| instalátor přibaluje Python i kola | `test_instalator_pribaluje_python_a_kola` | `vendor\python`, `vendor\wheels` |
| bootstrap instaluje jen z místních kol | `test_bootstrap_instaluje_jen_z_mistnich_kol` | `--no-index --find-links` |
| bootstrap ověří import živého režimu | `test_bootstrap_overi_import_google_genai` | `import pilot.live` |
| build instalátoru nepustí chybějící kolo | `test_build_installer_overi_google_genai` | jinak by vznikl rozbitý setup |
| `launch.cmd` předává argumenty | `test_launch_predava_argumenty` | `launch.cmd --live-check` |
| release workflow dělá čistou instalaci | `test_release_workflow_ma_cistou_instalaci` | bez systémového Pythonu |
| release workflow pustí `--live-check` | `test_release_workflow_ma_live_smoke` | zástupný klíč, jen preflight |
| dokumentace má kontrolní seznam | `test_release_checklist_obsahuje_live_smoke` | `docs/RELEASE.md` |

### Ruční ověření instalace

1. VM nebo sandbox bez Pythonu v `PATH`.
2. Spusť `voice-pilot-<verze>-setup.exe`; `install.log` musí skončit
   `Hotovo.` bez `CHYBA:`.
3. `python\python.exe -c "import google.genai; import pilot.live"` — bez
   `ImportError` a bez chybějící DLL.
4. `run.py --live-check` s `GEMINI_API_KEY` vypíše model i verzi balíčku
   a skončí 0. Bez klíče skončí 1 se srozumitelnou hláškou.
5. `run.py --live` se připojí a mluví; Ctrl+C hovor ukončí.
6. Klíč není v repu, v `install.log` ani v žádném commitnutém souboru.

