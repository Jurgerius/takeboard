# Fáze 2 – report

Stav: **hotovo.** Test na Pro Tools 2025.06 proběhl 25. 11. 2026 (testovací session 48 kHz, 25 fps,
armnuté stopy `Decca`, `Vla`, `Vc`, `Cb`, referenční `Decca`). Dvě věci zůstávají otevřené (níže).

## Co je hotové

| Úkol z `phase-2.md` | Stav |
| --- | --- |
| 1. Crate `tb-core` – logika záběrů bez I/O a bez hodin | hotovo |
| 2. Pravidla čísla záběru | hotovo, 19 scénářů |
| 3. Stav REC a spojení (300 ms, 2 s, IsStopping) | hotovo |
| 4. Párování souboru podle birth time | hotovo |
| 5. TC a délka z BWF, kontrola `GetMediaFileInfo` | hotovo |
| 6. Crate `agent` | hotovo, viz odchylky níže |
| 7. Bin `tb-agent` | hotovo |
| 8. Testy bez Pro Tools | hotovo: 19 scénářů `tb-core`, 2 testy agenta s falešným Pro Tools a skutečnou složkou |

`cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` a `cargo test --workspace`
jsou čisté (93 testů). `tb-core` nezávisí na `ptsl`, takže ho Codex v cloudu sestaví a otestuje.

### Jak to funguje

- `tb-core::Core` dostává události s časem (odpověď transportu, nový a smazaný soubor, hlavička
  souboru, stopy, record mode, otevření a zavření session) a vrací **stav displeje**
  (`display(now)`) a **záznamy záběrů** (`finalize`). Uvnitř nečte hodiny, takže všechna pravidla
  jsou testovaná deterministicky s časy z měření fáze 1.
- Stav displeje bez ověřeného stavu nemá číslo ani REC: typ `Display` to vynucuje (`shown` je
  `None`, kdykoli status není `Ok`). Neznámá hodnota enumu transportu je taky jen zešedlý displej.
- Záběr je **průchod**: od startu REC do `Stopped`. Soubor patří k průchodu, když vznikl po
  posledním `Stopped` před ním (s rezervou 50 ms na zpoždění odpovědi) a nejpozději na jeho konci.
  Soubor z cue fáze čeká, dokud PTSL neohlásí `Recording`. Pozdě ohlášený soubor se přiřadí
  zpětně, dokud záběr není uzavřený (1 s po konci průchodu).
- QuickPunch: další punch-in v témže průchodu je týž záběr (`punches` + 1, `rec_ms` se sčítá).
  Mimo QuickPunch je punch-in po punch-outu do `Playing` nový záběr a soubor narozený po
  punch-outu patří k němu.
- Číslo mezi záběry je přípona nejnovějšího souboru na referenční stopě podle času vzniku
  (přes všechny playlisty stopy), jak říká pravidlo 4. Smazání souboru ho nezmění a soubor
  smazaný před zapsáním záběru do logu zůstane u záběru.
- Agent: transport ve vlastní úloze (100 ms), session, stopy a record mode ve druhé (1 s), složka
  přes `FolderWatcher`. Displej se vyhodnocuje každých 50 ms. Po konci průchodu a 1 s počkání
  agent proskenuje složku (bible: kontrolní sken), přečte konečné hlavičky a uzavře záběr.
  `GetMediaFileInfo` běží zvlášť a jen vypíše shodu nebo rozdíl.
- Po 10 chybách v řadě se agent znovu zaregistruje (restart Pro Tools), nejvýš jednou za sekundu.

## Odchylky od zadání a bible

1. **Crate se jmenuje `tb-core`, ne `core`**: `core` je v Rustu vestavěný crate. Opraveno
   v `CLAUDE.md`.
2. **Session, stopy a record mode se zjišťují dotazem každou 1 s na všech verzích**, ne přes
   události `SessionOpened` / `SessionClosed` (2025.06+). Důvody: `PollEvents` smí mít jen jedno
   spojení na PTSL session, události stop se odebírají pro každou stopu zvlášť a dotaz každou
   1 s je stejně potřeba jako náhrada. Reakce na otevření session je tak do 1 s. Pokud bude
   rychlejší reakce potřeba, události jdou doplnit.
3. **Testy agenta používají falešný Pro Tools na úrovni traitu `Host`**, ne falešný gRPC server.
   Vygenerovaný gRPC kód je v `ptsl` privátní (pravidlo 2) a gRPC vrstvu už testuje `ptsl`
   (9 end-to-end testů z fáze 1). Agent se tak testuje se skutečnou složkou a FSEvents.
4. **Nový čtecí příkaz v typovaném API:** `GetRecordMode` (`Client::record_mode`). Je to `Get*`
   příkaz, allowlist se neměnil.
5. Když na referenční stopě soubor nevznikne, záznam dostane číslo z ostatních stop s příznakem
   `no_file` (bible: „po stopu se záběr zapíše s příznakem“). Bez jakéhokoli souboru zůstane
   číslo prázdné.

## Naměřené hodnoty (test na Pro Tools 2025.06)

| Co | Výsledek |
| --- | --- |
| 16 záběrů za sebou (32–47), pauzy od 350 ms, falešný start 0,3 s | **sedí všechno**: číslo, soubory na všech 4 stopách, TC start a délka. Falešný start je záběr (47). Číslo bylo potvrzené hned (soubor vzniká před `Recording`), jen jednou 50–350 ms „provisional“ |
| `GetMediaFileInfo` vs BWF | shoda timestampu i délky u všech souborů (přes 70 souborů) |
| Čísla na ostatních stopách | jiná (`Vla` 24, `Vc` a `Cb` 23 u záběru 32), správně v `mismatch`, číslo jen z `Decca` |
| QuickPunch, 4 punch-iny v jednom průchodu | **jeden záběr 48**, `punches` 4, REC 9,09 s, soubor 16,4 s (celý průchod), bez falešného „No file“ |
| Smazaný soubor (`Decca_49`, Clear → Delete) a další záběr | displej zůstal 49 / Next 50, další záběr 50 |
| Odarmovaná `Decca` | varování „Reference track not armed“, číslo 43 z `Vla` (náhradní), záznam s příznakem; po armování zpět 50 / 51 |
| Otevření session (Pro Tools ~3 s neodpovídá) | zešedlý displej, po 2 s „Pro Tools not connected“, pak zpět 50 / 51 |
| Zavřená session | **chyba:** místo „No session“ dál ukazoval „Take 50“ (viz Otevřené) |
| Restart Pro Tools | netestováno (scénář je jen v testech `tb-core`) |

Opraveno během testu: když nebyla armnutá žádná stopa, displej ukazoval „Take --“. Teď ukáže
poslední číslo referenční stopy s varováním (test `nothing_armed_still_shows_the_reference_take`).

## Nové závislosti a proč

Žádné. `agent` používá jen crates, které už ve workspace byly.

## Otevřené

- **Zavřená session se nepozná.** Při zavřené session displej dál ukazoval poslední číslo místo
  „No session“. Nejspíš `GetSessionPath` bez session vrací chybu, ne prázdnou cestu, a agent chyby
  tohoto dotazu ignoruje. Ověřit (`tb-probe raw GetSessionPath` se zavřenou session) a opravit
  na začátku fáze 3. Na stav REC to vliv nemá: transport se dál čte správně.
- **Náhradní číslo, když referenční stopa není armnutá.** Podle bible se bere nejvyšší číslo
  ostatních armnutých stop. V testovací session mají stopy různá čísla, takže displej skočil
  z 50 na 43. Ve skutečné session se stopy obvykle zakládají najednou a čísla sedí. Rozhodnout,
  jestli mezi záběry neukazovat dál číslo referenční stopy.
- Restart Pro Tools a znovupřipojení `tb-agent` na reálném Pro Tools.
- Přechod na UNKNOWN s `tb-probe watch --interval-ms 1000` (žádost z review fáze 1).
- Log se drží jen v paměti, SQLite přijde ve fázi 3.
- Nejstarší verze Pro Tools (2023.03) zatím neověřená.
