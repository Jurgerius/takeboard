# Fáze 1 – Spike: PTSL a soubory

Cíl: ověřit v praxi všechno, na čem TakeBoard stojí, dřív než začne vznikat appka.
Výstupem je terminálový nástroj `tb-probe` a report s naměřenými hodnotami.
Žádné okno, žádný log, žádný iPad.

## Úkoly

1. **Workspace.** Založ Cargo workspace (`crates/*`), `rust-toolchain.toml` se stable, `cargo fmt` a `clippy` bez varování.
2. **Crate `ptsl`.**
   - `build.rs` generuje klienta z `../../proto/PTSL.proto` (cesta jde přepsat proměnnou `PTSL_PROTO`). Když soubor chybí, build skončí srozumitelnou chybou, kde ho vzít (SDK z developer.avid.com).
   - `Client::connect()` → `RegisterConnection` (`company_name: "TakeBoard"`, `application_name: "TakeBoard"`) → `GetPTSLVersion`.
   - `Client::send(command, body_json)` s allowlistem příkazů (viz CLAUDE.md), mapováním `TaskStatus` a `response_error_json` na chybu a timeoutem.
   - `HostCapabilities` z verze hosta: které volitelné funkce jsou k dispozici.
   - Typované odpovědi jen pro to, co fáze potřebuje; enumy přijímají staré i nové aliasy.
3. **Bin `tb-probe`** s podpříkazy:
   - `version` – verze PTSL hosta a zjištěné capabilities.
   - `session` – název, cesta, sample rate, TC rate, start time.
   - `tracks` – název, typ, počet kanálů / formát, `is_record_enabled`.
   - `watch` – dotaz `GetTransportState` každých 100 ms (interval jde nastavit), vypisuje přechody stavů s časem. Na konci (Ctrl+C) statistika latence volání: min / průměr / p95 / max.
   - `events` – pokud host podporuje: odběr `SessionOpened`, `SessionClosed`, `TrackRecordEnabledStateChanged`, výpis událostí.
   - `files` – sleduje složku Audio Files aktuální session; u každého nového souboru vypíše název, výsledek parseru (stopa, číslo záběru, kanál), čas od posledního startu REC do vzniku souboru a po dokončení BWF TimeReference převedený na TC a délku. Kde je k dispozici, porovná s `GetMediaFileInfo`.
4. **Crate `watcher` – parser názvů** s unit testy na fixtures:
   - `Housle1_01.wav` → stopa `Housle1`, take 1
   - `Housle1_12.wav` → take 12
   - `Housle1_01-01` → klip z editu, nejde o nový záběr
   - `Housle1.01_03.wav` → stopa `Housle1.01` (playlist), take 3 – ověřit
   - `Decca_05.L.wav`, `Decca_05.R.wav` → stopa `Decca`, take 5, kanál L/R – ověřit
   - názvy stop s mezerami, tečkami, podtržítky a čísly (`Audio 1`, `Vn 1_A`, `Decca.L`)
   - Po testu na reálné session (níže) uprav fixtures podle skutečnosti.
5. **Crate `watcher` – BWF:** čtení chunku `bext` (TimeReference v samplech od půlnoci) a délky z `fmt` / `data`, bez závislosti na externí audio knihovně.

## Test na reálném Pro Tools (dělá Juraj, `tb-probe` běží vedle)

Na prázdné testovací session, 48 kHz, TC 25 fps:

1. Mono stopa `Vn1`: 3 záběry, jeden z nich falešný start pod 2 s.
2. Stereo stopa `Decca`: 2 záběry v interleaved session, pak přepnout session na non-interleaved a 2 další.
3. Na `Vn1` vytvořit nový playlist a nahrát 2 záběry.
4. Smazat jeden soubor ze session (Clear) a nahrát další záběr – pokračuje číslování?
5. Přejmenovat stopu a nahrát záběr.
6. Jeden záběr v QuickPunch.
7. 20 záběrů za sebou na 4 armnutých stopách (měření latence a shody čísel).

## Hotovo, když

- `tb-probe watch` zachytí start REC do 200 ms (p95).
- U 20 záběrů z bodu 7 sedí číslo z parseru se soubory v session.
- Existuje `docs/phase-1-report.md` s:
  - verzí Pro Tools a PTSL, na které se testovalo,
  - naměřenou latencí,
  - skutečnými názvy souborů pro body 1–6 (a opravenou tabulkou v bibli),
  - odpovědí, jestli soubor vzniká hned při startu REC a jestli je TimeReference zapsaný od začátku,
  - odpovědí, jestli je potřeba PTSL v Pro Tools zapínat v nastavení,
  - seznamem věcí, které se lišily od bible.
