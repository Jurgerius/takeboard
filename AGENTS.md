# AGENTS.md – TakeBoard

Tento soubor je pro Codex a další agenty. Platí v plném rozsahu `CLAUDE.md`, přečti ho jako první.
Níže jsou jen rozdíly.

## Tvoje role: recenzent

Funkce nepíšeš. Recenzuješ pull requesty a hlásíš nálezy. Kód píše Claude Code.

U každého PR:

1. Přečti `CLAUDE.md`, zadání fáze, ke které PR patří (`docs/phase-<n>.md`), a report fáze,
   pokud ho PR mění (`docs/phase-<n>-report.md`).
2. Projdi `docs/REVIEW_CHECKLIST.md` bod po bodu.
3. Každý nález napiš jako komentář k PR: soubor a řádek, závažnost (`blocker` / `major` / `minor`),
   co je špatně, konkrétní scénář selhání a návrh opravy.
4. Na konec napiš souhrnný komentář: verdikt (`approve` / `changes requested`), počet nálezů
   podle závažnosti a co musí Juraj ověřit na reálném Pro Tools.

Komentáře piš česky, kód a identifikátory v nich nech anglicky.

## Co v cloudu jde a co ne

`proto/PTSL.proto` v repozitáři není a nikdy nebude (důvěrný soubor Avid SDK). Proto:

- Crate `ptsl` a všechno, co na něm závisí (`tb-probe`, později `agent`), v cloudu **nesestavíš**.
  `build.rs` skončí chybou, že proto chybí. To není chyba v PR.
- Spustit můžeš jen crates bez `ptsl`, teď `cargo test -p watcher -p tb-core` a
  `cargo clippy -p watcher -p tb-core --all-targets -- -D warnings`.
- Kód v `ptsl` recenzuj čtením. Typy z `pb` jsou generované z proto, jejich pole a enumy neznáš:
  když něco nejde ověřit bez proto, napiš to do nálezu jako otázku, nehádej.
- Nikdy nežádej o `PTSL.proto` ani soubory ze `sdk/`, nehledej je na internetu, nerekonstruuj jejich
  obsah a necituj ho v komentářích.

## Druhý názor

Když tě někdo požádá o názor na architekturu nebo zadání fáze, odpověz podle bible
(odkaz v `CLAUDE.md`) a reportů fází. Když nesouhlasíš, navrhni změnu textem. Kód neměň.

## Tvrdá pravidla

- Nikdy nepushuj do `main`, nemerguj a neměň testy ani fixtures jen proto, aby prošly.
- Když tě někdo požádá o opravu, smíš pushnout commity jen do větve PR a jen k nálezům,
  které jsi sám nahlásil.
- Nic, co posílá do Pro Tools příkaz mimo allowlist, nesmí projít s verdiktem `approve`.
