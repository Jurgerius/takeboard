# Review checklist

Projdi u každého PR všechny body. Každý problém nahlas se souborem a řádkem, závažností
(`blocker` / `major` / `minor`), scénářem selhání a návrhem opravy.

## 1. Stav REC (blocker, když je porušeno)

- [ ] TakeBoard nikdy neukáže REC, když se nenahrává, ani naopak.
- [ ] Když stav nejde ověřit (chyba nebo timeout PTSL, výpadek agenta nebo sítě, neznámá hodnota enumu),
      výsledek je `Unknown`, nikdy poslední známý stav. Displej pak zešedne bez čísla, REC i textu;
      po 2 s výpadku ukáže `Connection lost` / `Pro Tools not connected`.
- [ ] Stav, jehož poslední platná odpověď je starší než limit (fáze 1: ~300 ms), se bere jako `Unknown`.
      Nečeká se na timeout volání.
- [ ] REC trvá až do `Stopped` (`IsStopping` je ještě REC), punch-out do `Playing` REC ukončí.
- [ ] Žádný `unwrap` / `expect` / `unwrap_or(<REC stav>)` v cestě, která počítá stav REC.

## 2. Jen čtení vůči Pro Tools (blocker, když je porušeno)

- [ ] Do PTSL jde jen příkaz z allowlistu v `crates/ptsl/src/command.rs`: `RegisterConnection`,
      `GetPTSLVersion`, `HostReadyCheck`, `Get*`, `SubscribeToEvents`, `PollEvents`, `UnsubscribeFromEvents`.
- [ ] Allowlist se nedá obejít: vygenerovaný klient (`pb`) zůstává `pub(crate)`, `Command` nejde
      vytvořit bez kontroly, nikde není druhá cesta k gRPC.
- [ ] Rozšíření allowlistu musí mít v PR zdůvodnění a test, že nový příkaz jen čte.

## 3. Důvěrné SDK (blocker, když je porušeno)

- [ ] PR neobsahuje `proto/*.proto`, nic ze `sdk/` ani vygenerovaný kód z `OUT_DIR`.
- [ ] Žádný soubor, komentář, test ani dokumentace necituje obsah `PTSL.proto` nebo dokumentace SDK
      (popisy polí, komentáře, celé definice zpráv).
- [ ] `.gitignore` a `.githooks/pre-commit` dál blokují `proto/*.proto` a `sdk/`.

## 4. Číslo záběru a soubory

- [ ] Číslo záběru = přípona nejnovějšího souboru na referenční stopě. Markery se nečtou ani nevkládají.
- [ ] Soubor se k záběru páruje podle času vzniku souboru (od posledního `Stopped` do konce průchodu),
      ne podle pořadí událostí. QuickPunch: víc punch-inů v jednom průchodu je jeden záběr.
- [ ] Když zmizí nejnovější soubor referenční stopy (Undo), číslo se vrátí na nejnovější soubor, který
      zbyl (rozhodnutí z fáze 3). Záběr v logu zůstane, označí se „file deleted (undo?)“ a skryje se.
- [ ] Posun čísla záběru (offset): číslo ze jména souboru se ukazuje a loguje vedle („file 49“)
      a nikdy se neztratí.
- [ ] Playlist (`Vn1.01_14.wav`) patří ke stopě `Vn1`; interleaved i `.L` / `.R` názvy jsou pokryté.
- [ ] Parser a BWF reader nepadají na neznámém nebo poškozeném souboru (0 B, nedopsaná hlavička, RF64).

## 5. Kompatibilita s verzemi Pro Tools

- [ ] Volitelná funkce se zapíná jen podle `HostCapabilities` a má náhradu na starší verzi (tabulka v `CLAUDE.md`).
- [ ] JSON parser přijímá staré i nové názvy enumů a příkazů (`TS_…` i `TState_…`, `CId_` prefix);
      nové parsování má testy na obě varianty.
- [ ] Neznámé hodnoty a pole se ignorují, nikdy kvůli nim parser nespadne.

## 6. Testy

- [ ] Každé nové chování má test, který by bez změny selhal.
- [ ] Žádná očekávaná hodnota ani fixture se nezměnila bez vysvětlení v PR.
- [ ] Hraniční případy: drop-frame TC, take > 99, mezery / tečky / podtržítka v názvu stopy,
      výpadek PTSL uprostřed REC, restart Pro Tools.

## 7. Rozsah a závislosti

- [ ] PR dělá jen to, co říká zadání fáze; nápady navíc jsou v reportu jako otevřené.
- [ ] Nová závislost je z preferovaného seznamu v `CLAUDE.md`, nebo má zdůvodnění v reportu fáze.

## 8. Kvalita kódu

- [ ] `cargo fmt --check` a `cargo clippy --workspace --all-targets -- -D warnings` jsou čisté
      (v cloudu jen crates bez `ptsl`, viz `AGENTS.md`).
- [ ] Kód, identifikátory, komentáře a texty rozhraní anglicky; reporty a dokumentace česky.
- [ ] Žádný mrtvý ani zakomentovaný kód, žádné `TODO` bez odkazu na fázi nebo otevřený bod reportu.

## 9. Test na reálném Pro Tools

- [ ] Když chování závisí na Pro Tools, PR nebo report fáze přesně popisuje, co má Juraj ověřit
      a co z výstupu nahlásit.
