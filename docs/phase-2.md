# Fáze 2 – Soubory a číslo záběru

Cíl: TakeBoard sám a spolehlivě pozná každý záběr, jeho číslo, TC a délku, a ví, co má ukázat
displej. Pořád bez okna: výstupem je logika v knihovně, která jde celá otestovat bez Pro Tools,
a terminálový nástroj `tb-agent`, který ukazuje totéž, co později okno a iPad.

Platí bible (sekce Napojení na Pro Tools, Pravidla čísla záběru, Chybové stavy) a rozhodnutí
z `docs/phase-1-report.md`. Když se tohle zadání s biblí rozchází, platí bible a řekni to.

## Úkoly

1. **Crate `tb-core` – logika záběrů bez I/O.**
   - Název: `core` z `CLAUDE.md` koliduje s vestavěným crate `core` v Rustu, proto balíček
     `tb-core`. V `CLAUDE.md` to uprav.
   - Vstupem jsou události s časem: odpověď transportu (`TransportState` + čas), „stav zastaralý“,
     chyba spojení, nový soubor (název, birth time, BWF hlavička), smazaný soubor, seznam stop
     (armnuté stopy), record mode (QuickPunch ano/ne), otevření a zavření session.
   - Výstupem je **stav displeje** a **záznamy záběrů**:
     - displej: spojení (OK / zešedlý bez textu / text po 2 s), REC ano/ne, číslo záběru,
       příznak „předběžné“, „Next: NN+1“, varování;
     - záznam: `take`, `tc_start`, `tc_end`, `duration`, `ref_track`, `mismatch`, příznaky
       (bez souboru, náhradní číslo), `recorded_at` (pole podle tabulky v bibli; štítky až ve fázi 3).
   - Logika je čistá funkce / stavový automat nad událostmi s explicitním časem (žádné
     `Instant::now()` uvnitř), aby šla testovat deterministicky.
2. **Pravidla čísla záběru** (bible, Pravidla čísla záběru):
   - číslo = přípona nejnovějšího souboru na referenční stopě; playlist `Vn1.01` patří ke stopě `Vn1`;
   - mezi záběry velké číslo posledního záběru a „Next: NN+1“;
   - start REC: hned REC, číslo předběžně NN+1; potvrdí se podle souboru;
   - soubor na referenční stopě nevznikne do 2 s: varování „No file on reference track“;
   - referenční stopa není armnutá: varování před startem i během REC, číslo z nejvyššího čísla
     ostatních armnutých stop, označené jako náhradní;
   - čísla mezi armnutými stopami se liší: záznam dostane `mismatch` se seznamem stop a čísel;
   - číslo nikdy neklesne kvůli smazanému souboru;
   - změna referenční stopy platí od dalšího záběru;
   - QuickPunch: víc punch-inů v jednom průchodu Play je jeden záběr (jeden záznam), bez varování
     „No file“ u dalších punch-inů; `tc_start` je pak začátek souboru (start průchodu).
3. **Stav REC a spojení** (tvrdé pravidlo 1):
   - REC svítí až do `Stopped` (`TransportState::rec_state_after`), punch-out do `Playing` REC ukončí;
   - poslední platná odpověď starší než 300 ms: stav `Unknown`, displej zešedne bez čísla,
     REC i textu; po 2 s výpadku text (`Pro Tools not connected`, `Connection lost`);
   - neznámý úsek uprostřed záběru záběr neukončí; záběr ukončí jen ověřený stop.
4. **Párování souboru se záběrem podle birth time souboru**, ne podle pořadí událostí. Soubor patří
   k REC, když vznikl po posledním `Stopped` před tímto REC a nejpozději při jeho stopu (pokrývá
   cue fázi i QuickPunch, kde soubor vzniká už při startu Play). Pozdě ohlášený soubor (FSEvents
   zpoždění) se přiřadí podle birth time zpětně.
5. **TC a délka:** `tc_start` z BWF `TimeReference`, `tc_end` a `duration` z délky souboru po
   dokončení hlavičky. Kde je `GetMediaFileInfo` (2025.06+), ověř jím a rozdíl nahlas; na starších
   verzích jen BWF.
6. **Crate `agent`** spojuje `ptsl` a `watcher` a krmí `tb-core` událostmi:
   - transport v samostatné úloze s hlídáním stáří odpovědi (jako `tb-probe` po review);
   - session: události `SessionOpened` / `SessionClosed`, na starších verzích dotaz
     `GetSessionPath` každou 1 s; při změně session nové sledování složky a nové načtení souborů;
   - armnuté stopy: `GetTrackList` každou 1 s (na 2025.06 událost `TrackRecordEnabledStateChanged`
     není); record mode `GetRecordMode` při startu REC;
   - po každém stopu kontrolní proskenování složky Audio Files (bible: vynechaná událost FS);
   - jen příkazy z allowlistu, nic nového do allowlistu nepřidávej.
   - WebSocket zatím ne (síťový režim je fáze 6).
7. **Bin `tb-agent`** (v crate `agent`): `tb-agent --ref <stopa>` vypisuje změny stavu displeje
   a po každém záběru jeho záznam. Na konci (Ctrl+C) tabulku všech záběrů z běhu. Log se zatím
   drží jen v paměti (SQLite je fáze 3).
8. **Testy bez Pro Tools:** scénáře nad `tb-core` s časy převzatými z měření fáze 1 a testu
   20 záběrů: normální záběr, falešný start, soubor před `Recording` (cue), pozdě ohlášený soubor,
   rychlé záběry s pauzou < 1 s, QuickPunch se dvěma punch-iny, smazaný soubor, playlist,
   nearmnutá referenční stopa, různá čísla mezi stopami, výpadek 300 ms a 2 s uprostřed záběru,
   `IsStopping`, punch-out do `Playing`, restart Pro Tools. Testy `agent` proti falešnému PTSL
   serveru jako ve fázi 1.

## Test na reálném Pro Tools (dělá Juraj, `tb-agent --ref Decca` běží vedle)

Stejná testovací session (48 kHz, 25 fps), armnuté stopy `Decca`, `Vla`, `Vc`, `Cb`:

1. 20 záběrů za sebou, některé s pauzou kratší než 1 s, jeden falešný start pod 1 s.
2. Jeden průchod v QuickPunch se dvěma punch-iny.
3. Smazat poslední soubor (Clear → Delete) a nahrát další záběr.
4. Odarmovat `Decca`, nahrát záběr, zase armovat.
5. Zavřít a znovu otevřít session (Pro Tools při tom až ~2 s neodpovídá): sledovat zešednutí,
   text po 2 s a návrat s novým sledováním složky.
6. Ukončit a znovu spustit Pro Tools, pak nahrát záběr.

## Hotovo, když

- U 20 záběrů z bodu 1 sedí v `tb-agent` číslo, `tc_start` a délka se soubory v session
  (a s `GetMediaFileInfo`).
- Body 2–6 se chovají podle bible a rozhodnutí z fáze 1 (QuickPunch jeden záznam, číslo neklesne,
  náhradní číslo s varováním, zešednutí do 300 ms a text po 2 s, nová session = nové sledování,
  po restartu Pro Tools se `tb-agent` sám znovu připojí).
- `cargo fmt`, `clippy -D warnings` a `cargo test --workspace` jsou čisté.
- Existuje `docs/phase-2-report.md`: co je hotové, co se naměřilo, co se lišilo od bible,
  nové závislosti se zdůvodněním a otevřené body.
- PR do `main` prošel review Codexu podle `AGENTS.md`.
