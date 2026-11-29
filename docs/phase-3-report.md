# Fáze 3 – report

Stav: **hotovo.** Test na Pro Tools 2025.06 proběhl 29. 11. 2026 v testovací session.

## Co je hotové

| Úkol z `phase-3.md` | Stav |
| --- | --- |
| Otevřený bod 1: zavřená session | hotovo, ověřeno naživo: Pro Tools vrací `PT_NoOpenedSession`, displej ukáže „No session“ |
| Otevřený bod 2: číslo mezi záběry při nearmnuté referenční stopě | hotovo podle rozhodnutí: číslo referenční stopy s varováním, náhradní číslo jen během REC a v záznamu |
| Otevřený bod 3: automatická referenční stopa | hotovo: první armnutá audio stopa v pořadí session, jinak první audio stopa; uloží se k session |
| 1. Log v SQLite | hotovo (`tb_core::log`): `<session>/TakeBoard/takes.sqlite`, záloha v datech appky, schéma s verzí |
| 2. Štítky | hotovo: štítek platí dál, oprava u staršího záběru, skrytí z exportu, číslo nejde přepsat |
| 3. Tauri appka | hotovo: Take window a hlavní okno (log) |
| 4. Frontend bez Node toolchainu | hotovo: statické HTML/CSS/JS v `crates/app/ui` |
| 5. Testy | hotovo: log (4), automatická reference a číslo mezi záběry (scénáře), změna reference z appky (agent), záběr pod kurzorem |
| Navíc: přehrávaný záběr | hotovo: při Play má Take window zelené pozadí a ukazuje číslo a štítek přehrávaného záběru |
| Navíc: jeden zapisovatel logu | hotovo: zámek u souboru logu, druhá instance appky do logu nezapisuje |

`cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` a `cargo test --workspace`
jsou čisté (110 testů). Spuštění: `cargo run -p app` (binárka `takeboard`).

### Jak to funguje

- Agent běží uvnitř appky. Appka přijímá jeho události (displej, záběr, session, stopy,
  referenční stopa) a posílá oběma oknům celý stav (`state`). Okna volají příkazy: referenční
  stopa, štítek pro další záběr, oprava štítku u záběru, skrytí, vždy navrchu.
- Log se otevře při otevření session. Nastavení session (referenční stopa, poslední štítek) je
  v tabulce `settings` v témže souboru, takže cestuje se session.
- Zápis jde do SQLite hned (WAL, `synchronous = FULL`), takže pád appky nic nesmaže.
- **Restart po pádu:** záběr, který běžel při startu appky, se přiřadí podle nedokončené hlavičky
  (fáze 2). Záběry, které skončily, když appka neběžela, se po startu doplní ze souborů
  referenční stopy s příznakem „recovered after restart“ (bible: „rozpracovaný záběr se doplní ze
  souboru“). Jen když log už nějaké záběry má, aby se do nového logu nepřidala celá historie.
- **Přehrávaný záběr:** PTSL nemá pozici playheadu (příkaz ani událost). Agent se čtyřikrát za
  sekundu ptá na `GetTimelineSelection` (kurzor = místo, odkud se pustí Play) a appka najde záběr
  z logu, jehož soubor tu pozici pokrývá (TC start a délka). Při Play je Take window jemně zelené,
  ukazuje číslo a štítek toho záběru a „Playing“; v logu je řádek označený. Při REC má přednost
  červená. Funguje, dokud klipy zůstanou na místě nahrání; když přehrávání přejede do dalšího
  záběru, ukazuje dál ten, kde začalo.
- **Jeden zapisovatel:** log drží zámek (`takes.lock`). Druhá spuštěná appka log neotevře a napíše
  „another TakeBoard is already logging this session“. Při testu běžely omylem dvě appky
  a záběry 47 a 48 se zapsaly dvakrát; to už nejde.
- Take window nikdy nebere fokus: vzniká s `focus: false` a appka nikde nevolá `set_focus`.
  Zavření okna ho jen skryje, zpět ho vrátí tlačítko v hlavním okně.

## Odchylky od zadání a bible

1. **Automatická referenční stopa**, **číslo mezi záběry** a **přehrávaný záběr** jsou rozhodnutí
   Juraje (29. 11. 2026); do bible zapsané jako návrhy.
2. **Zkratka ⌘L funguje jen v okně TakeBoardu**, ne globálně. Globální zkratka (když je vpředu
   Pro Tools) by potřebovala plugin `tauri-plugin-global-shortcut` a kolidovala by se zkratkami
   Pro Tools. Rozhodnout, jestli je potřeba.
3. **Záloha logu v datech appky** se použije jen tehdy, když do složky session nejde zapsat;
   nezrcadlí se průběžně. Bible mluví o „kopii jako cache“; průběžné zrcadlení jde doplnit.
4. **Ukončení appky** neuzavírá záběr, který čeká na sekundu ustálení hlaviček; po dalším startu
   ho doplní obnova ze souborů.

## Nové závislosti a proč

| Crate | Proč |
| --- | --- |
| `tauri`, `tauri-build` (2.x) | okna appky (preferovaná knihovna z `CLAUDE.md`) |
| `rusqlite` s `bundled` | log v SQLite (preferovaná knihovna); `bundled` přibalí SQLite, aby build nezávisel na verzi v systému |

Nic se neinstalovalo do systému, Tauri CLI není potřeba.

## Test na reálném Pro Tools 2025.06

| Bod `phase-3.md` | Výsledek |
| --- | --- |
| 1. Referenční stopa, štítek, záběry | appka sama vybrala `Vla` (první armnutá), záběry 44–46 se zapsaly, štítek „Dvořák 9 / II / 45-80“ u nového záběru |
| 2. Oprava štítku, skrytí | Bars u záběru 45 opraven, záběr 44 skrytý |
| 3. Restart appky | log, oprava, skrytí, štítek i referenční stopa zpátky |
| 4. Zavření a otevření session | „No session“, pak zpět s logem session |
| 5. Fokus při REC | Pro Tools zůstal vpředu (Juraj: v pořádku) |
| 6. Take window | vždy navrchu, změna velikosti; Juraj spokojen |
| Přehrávaný záběr | zelené pozadí a číslo přehrávaného záběru (Juraj: spokojen) |
| Chyba nalezená testem | dvě běžící appky zapsaly záběry dvakrát → opraveno zámkem logu |

Pád appky během REC (zabití procesu) se zvlášť netestoval; obnova ze souborů je pokrytá kódem
a záběr, který běží při startu, testy z fáze 2.

## Otevřené

- Zabití appky během REC na reálném Pro Tools (obnova ze souborů).
- Přehrávaný záběr při session, která nezačíná v 00:00:00:00: ověřit, že pozice z
  `GetTimelineSelection` a TimeReference z BWF jsou ve stejné časové ose.
- Globální zkratka pro štítek (viz odchylka 2).
- Ikona appky je provizorní.

