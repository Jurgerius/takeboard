# Fáze 3 – Mac appka

Cíl: první appka, kterou jde použít u Pro Tools. Plovoucí okno s číslem záběru a REC, hlavní okno
s logem a štítky a log uložený v SQLite, takže pád ani zavření appky nic nesmaže. Agent běží
uvnitř appky (lokální režim). iPad je fáze 4, exporty fáze 5.

Platí bible (sekce Pracovní postup v sále, Log záběrů a datový model, Rozhraní Mac appky,
Chybové stavy) a rozhodnutí z reportů fází 1 a 2. Když se tohle zadání s biblí rozchází, platí
bible a řekni to.

## Nejdřív: otevřené body z fáze 2

1. **Zavřená session.** Ověř `tb-probe raw GetSessionPath` se zavřenou session (Juraj zavře session)
   a oprav agenta, aby displej ukázal „No session“. Test s falešným Pro Tools.
2. **Číslo mezi záběry při nearmnuté referenční stopě.** Rozhodnutí (Juraj, 29. 11. 2026): mezi
   záběry dál číslo referenční stopy s varováním „Reference track not armed“. Náhradní číslo
   z ostatních armnutých stop jen během REC a v záznamu záběru (jako dosud). Zapsat do bible.

3. **Automatická referenční stopa.** Rozhodnutí (Juraj, 29. 11. 2026): když session ještě nemá
   uloženou referenční stopu, appka vybere sama první armnutou audio stopu podle pořadí v session
   (když není armnutá žádná, první audio stopu) a ukáže, kterou vybrala. Zvukař ji může změnit,
   volba se uloží k session a dál se automaticky nemění. Liší se od bible („zvukař jednou zvolí“),
   zapsat do bible.

## Úkoly

1. **Log v SQLite** (crate `tb-core`, nebo nový modul vedle logiky záběrů):
   - soubor `<složka session>/TakeBoard/takes.sqlite`, kopie v datech appky jako cache,
     když složka session není zapisovatelná (bible);
   - zápis po každé události (nový záběr, změna štítku, skrytí), aby pád nic nesmazal;
   - pole podle bible: `take`, `tc_start`, `tc_end`, `duration`, `work`, `movement`, `bars`,
     `ref_track`, `mismatch`, `hidden`, `recorded_at`; navíc z fáze 2 `no_file`, `fallback`,
     `punches` a seznam souborů;
   - nastavení session: referenční stopa, poslední štítek, název projektu pro export;
   - po otevření session se log načte a číslování pokračuje (bible: Pracovní postup, bod 1);
   - schéma s verzí (migrace), aby šlo později přidávat sloupce.
2. **Štítky:** Work / Movement / Bars pro další záběr. Štítek platí i pro další záběry, dokud se
   nezmění. Štítek u staršího záběru jde opravit kdykoli. Číslo záběru ručně přepsat nejde, záběr
   jde jen skrýt z exportu (bible).
3. **Crate `app` (Tauri):**
   - **Take window:** malé plovoucí okno, velké číslo, pod ním štítek; při REC červené pozadí nebo
     rámeček a běžící čas; volitelně vždy navrchu; měnitelná velikost, číslo se škáluje; malá
     kontrolka spojení (Pro Tools / session / referenční stopa); zešednutí podle pravidla 1.
   - **Hlavní okno (Log):** nahoře session, výběr referenční stopy ze seznamu stop, stav spojení;
     pole štítku; tabulka záběrů, nejnovější nahoře, štítky upravitelné v buňce, skrytí záběru;
     tlačítka exportu zatím neaktivní (fáze 5); místo pro QR kód (fáze 4).
   - **Klávesnice:** zkratka pro skok do pole Work, Tab mezi poli, Enter potvrdí.
   - **TakeBoard nesmí krást fokus Pro Tools**, když začne nahrávání.
   - Varování z `tb-core` (No file on reference track, Reference track not armed, No reference
     track) jsou vidět v obou oknech.
4. **Frontend bez Node toolchainu, pokud to jde:** statické HTML/CSS/JS přímo v appce, ať jde
   projekt sestavit jen přes `cargo`. Stejný frontend pak použije iPad (fáze 4).
5. **Testy:** log (zápis, načtení, pokračování číslování, migrace, nezapisovatelná složka),
   štítky (platí dál, oprava staršího), napojení appky na agenta bez Pro Tools (falešný `Host`).

## Instalace a závislosti

- Nové závislosti: `tauri`, `tauri-build`, `rusqlite` (z preferovaného seznamu); každou další
  zdůvodnit v reportu.
- **Nic neinstaluj bez souhlasu.** Tauri jde sestavit přes `cargo`. Když bude potřeba Tauri CLI
  (`cargo install tauri-cli`) nebo cokoli dalšího, zeptej se.

## Test na reálném Pro Tools (dělá Juraj)

1. Spustit appku, zvolit referenční stopu `Decca`, vyplnit štítek, nahrát 5 záběrů.
2. Opravit štítek u staršího záběru, jeden záběr skrýt.
3. Zavřít appku a znovu spustit: log i štítky jsou zpátky, číslování pokračuje.
4. Zavřít a otevřít session: displej „No session“, pak zpět, log patří k session.
5. Během REC psát do jiné appky a zpět do Pro Tools: TakeBoard nebere fokus.
6. Plovoucí okno vždy navrchu, změna velikosti, číslo čitelné z několika metrů.

## Hotovo, když

- Body 1–6 testu se chovají podle bible.
- Log přežije zavření appky i pád (zabít proces během REC, po startu je záběr v logu).
- Otevřené body z fáze 2 jsou vyřešené nebo rozhodnuté.
- `cargo fmt`, `clippy -D warnings` a `cargo test --workspace` jsou čisté.
- Existuje `docs/phase-3-report.md` (co je hotové, co se lišilo od bible, nové závislosti, otevřené).
- PR do `main` prošel review Codexu.
