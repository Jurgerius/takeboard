# Fáze 4 – iPad displej a lehká appka

Cíl: iPad (a jakýkoli prohlížeč v síti) ukazuje číslo záběru, REC a posledních 10 záběrů.
Nic se na něj neinstaluje. Appka zůstane co nejjednodušší, co nejmenší a co nejméně náročná na
CPU a RAM (přání Juraje, 29. 11. 2026). Po této fázi je hotové MVP (bible: fáze 1–4 v lokálním
režimu). Export CSV přibyl na konci fáze 4 (Excel a PDF se nedělají).

Platí bible (sekce Webový displej pro iPad, Chybové stavy) a pravidla z `CLAUDE.md`. Když se
tohle zadání s biblí rozchází, platí bible a řekni to.

## Nejdřív: úklid po fázi 3

1. **`docs/REVIEW_CHECKLIST.md`, bod 4** stále říká „Číslo nesmí klesnout, když soubor zmizí“.
   Od fáze 3 platí rozhodnutí Juraje: po Undo se číslo vrátí na nejnovější soubor, který zbyl.
   Přepsat, ať Codex nehlásí chybu podle starého pravidla.
2. **Heartbeat iPadu:** bible měla 1 s a 3 s, což odporuje pravidlu 1. Bible je už opravená
   (29. 11. 2026): po 300 ms bez zprávy displej zešedne, po 2 s ukáže „Connection lost“. Stejně
   jako okna na Macu.

## Úkoly

1. **Crate `server`** (`axum` + `tokio`, preferované knihovny):
   - HTTP a WebSocket na jednom portu, výchozí `8710`; když je obsazený, zkusí další a appka
     ukáže skutečnou adresu.
   - Poslouchá v lokální síti. **iPad jen čte:** server od klienta nepřijímá žádné příkazy.
     Zprávy od klienta (kromě ping/close) zahodí. Žádná cesta z webu do logu ani do PTSL.
   - Statické soubory jsou zabalené v binárce (`include_str!` / `include_bytes!`), nic se
     nečte z disku a nic nestahuje z internetu.
   - Server běží v procesu appky (lokální režim). Dostává stejný stav, jaký appka posílá oknům:
     displej, štítek, posledních 10 záběrů a heartbeat. Posílá ho všem klientům, aspoň každých
     100 ms, i když se nic nemění (to je heartbeat). Nový klient dostane hned celý stav.
   - Pomalý nebo zaseknutý klient nesmí zdržet ostatní ani agenta: zahodí se starší zprávy,
     ne nová. Vždy platí jen poslední stav.
2. **Webová stránka** (statické HTML/CSS/JS bez Node, jako v appce; sdílet `common.js`
   a styly, kde to dává smysl):
   - Nahoře velké číslo a štítek. Při REC červená plocha a běžící čas. Pod tím posledních
     10 záběrů: číslo (s „file N“ při posunu), štítek, TC start, délka.
   - Tmavý motiv, čitelné z několika metrů, na výšku i na šířku. Logo podle `docs/brand.md`.
   - **Pravidlo 1:** 300 ms bez zprávy = šedý displej bez čísla, REC a textu, po 2 s
     „Connection lost“. Stránka se sama znovu připojí. Nikdy neukazuje poslední známý stav.
     Stejně se chová, když appka pošle Unknown nebo některý chybový stav.
   - Režim jen s číslem: `/?mode=number` (bible: volitelně pro dirigenta).
   - Zařízení se nesmí uspat: zkusit Screen Wake Lock. **Ověřit na iPadu**, jestli funguje
     přes obyčejné `http://` v lokální síti (API může chtít zabezpečený kontext). Když ne,
     ukázat v nápovědě: Nastavení → Displej → Automatické zamknutí → Nikdy, nebo Asistovaný
     přístup. Žádné triky s přehráváním skrytého videa, pokud to Juraj neschválí.
3. **QR kód v hlavním okně appky** (místo připravené ve fázi 3): adresa
   `http://<mac>.local:<port>/` a pod ní jako text. Když `.local` nejde, i IP adresa.
   Knihovna `qrcode` z bible, bez výchozích features (jen SVG jako text, bez `image`).
4. **Lehkost appky** (nové, přání Juraje):
   - Změřit před změnami a po nich: velikost release binárky (`takeboard`), RAM (RSS) a CPU
     appky v klidu, při REC a s připojenými 3 klienty. Výsledky dát do reportu.
   - Release profil ve workspace: `lto`, `codegen-units = 1`, `strip`, `panic` ponechat
     `unwind` (kvůli zámku logu a SQLite). Zkusit `opt-level = "s"` a změřit, jestli se to
     vyplatí.
   - Projít závislosti (`cargo tree`, `cargo bloat`, pokud je nainstalovaný, jinak se
     zeptat): vypnout nepotřebné features (tokio, tonic, tauri, rusqlite). Žádnou novou
     závislost jen kvůli pohodlí.
   - Projít smyčky agenta: tick 50 ms, transport 100 ms, kurzor 250 ms, pomalé dotazy 1 s.
     Nic nezrychlovat. Zpomalit jen to, co neohrozí pravidlo 1 a zpoždění REC (fáze 1:
     pod 200 ms). Kurzor ptát jen tehdy, když se nenahrává. Posílat oknům stav jen při změně
     a heartbeat zvlášť, pokud to ušetří práci webview.
   - Frontend: žádné animace, které běží pořád (běžící čas překreslovat jen při REC, nejvýš
     10× za sekundu), žádné knihovny.
   - Cokoli většího (výměna knihovny, jiná architektura) jen jako návrh v reportu, ne v kódu.
5. **Testy:**
   - server: nový klient dostane stav hned, zprávy od klienta se ignorují, pomalý klient
     nezdrží ostatní, port obsazený → další port;
   - stránka: logika watchdogu (300 ms, 2 s) pokrytá testem, pokud jde bez Node; jinak
     popsat ruční test v reportu;
   - stav pro web obsahuje Unknown a chybové stavy, nikdy poslední známý stav.

## Instalace a závislosti

- Nové závislosti: `axum`, `qrcode` (obě v bibli). Každou další zdůvodnit v reportu.
- **Nic neinstaluj bez souhlasu** (ani `cargo bloat`).
- macOS se při prvním spuštění zeptá na povolení přístupu do lokální sítě. To je v pořádku,
  napsat to do reportu a do nápovědy.

## Test na reálném Pro Tools (dělá Juraj)

1. Spustit appku, naskenovat QR kód iPadem, stránka se otevře v Safari.
2. Nahrát 3 záběry: iPad ukazuje REC a číslo zároveň s Macem, po záběru je v seznamu.
3. Vypnout na iPadu Wi-Fi: do 300 ms šedý displej, po 2 s „Connection lost“. Zapnout: sám se
   připojí a ukáže aktuální stav.
4. Ukončit appku na Macu: iPad zešedne stejně jako v bodě 3.
5. Dva prohlížeče najednou (iPad a telefon nebo Mac), jeden v režimu `?mode=number`.
6. Nechat iPad 15 minut ležet: neuspí se (nebo platí nápověda k Automatickému zamknutí).
7. Monitor aktivity: CPU a paměť appky v klidu a při REC odpovídají reportu.

## Hotovo, když

- Body 1–7 testu se chovají podle bible.
- Naměřená velikost, RAM a CPU jsou v reportu, před změnami a po nich.
- `cargo fmt`, `clippy -D warnings` a `cargo test --workspace` jsou čisté.
- Existuje `docs/phase-4-report.md` (co je hotové, co se lišilo od bible, nové závislosti,
  měření, otevřené).
- PR do `main` prošel review Codexu.
