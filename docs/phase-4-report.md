# Fáze 4 – report

Stav: **hotovo**. Test na iPadu a Pro Tools prošel (body 1–6), CPU při REC se neměřilo.
Bible a `CLAUDE.md` jsou přepsané na „jen CSV“ (30. 11. 2026).

## Co je hotové

| Úkol z `phase-4.md` | Stav |
| --- | --- |
| Úklid: `REVIEW_CHECKLIST.md`, bod 4 | hotovo: místo „číslo nesmí klesnout“ platí pravidlo z fáze 3 (Undo), přidaný bod o posunu čísla |
| Úklid: heartbeat iPadu v bibli | hotovo už při zadání: 300 ms zešedne, po 2 s „Connection lost“ |
| 1. Crate `server` | hotovo: `axum`, HTTP a WebSocket na portu 8710 (obsazený → další z 10), jen GET, zprávy od stránky se zahodí |
| 2. Webová stránka | hotovo: číslo, štítek, REC s časem, posledních 10 záběrů, přehrávaný záběr zeleně, `?mode=number`, tmavý motiv, logo |
| 3. QR kód v hlavním okně | hotovo: tlačítko „iPad display“ v patičce ukáže QR kód `http://<jméno>.local:8710/` a IP adresu |
| 4. Lehkost appky | hotovo, měření níže |
| 5. Testy | hotovo: server 7 testů, data pro web 1, agent 1 (kurzor během REC) |

| Navíc: export CSV (Juraj, 30. 11. 2026: „nech jen CSV, PDF a Excel ne“) | hotovo, viz níže |

`cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` a `cargo test --workspace`
jsou čisté (138 testů).

### Export CSV

- Tlačítko **Export CSV** v patičce okna logu (Excel a PDF zmizely). Soubor se uloží do
  složky session Pro Tools vedle `.ptx` (Juraj, 30. 11. 2026: podsložka `TakeBoard`
  vypadala jako složka appky) a ukáže se ve Finderu. Když složka session nejde zapsat
  a log je v datech appky, uloží se vedle logu. Pod tlačítkem je jméno uloženého souboru, při chybě její text.
- Název podle bible: `<projekt>_<session>_<YYYY-MM-DD>_takes.csv`. Projekt zatím nejde
  v appce nastavit, takže je `<session>_<datum>_takes.csv`. Další export téhož dne soubor
  přepíše (je to vždy celý log).
- Obsah podle bible: UTF-8 s BOM, jeden řádek = jeden záběr, od nejstaršího, skryté
  a vrácené (Undo) záběry se vynechají. Sloupce: Take, File take (číslo ze souboru při
  posunu), TC start, TC end, Length (s), Work, Movement, Bars, Notes, Recorded (místní
  čas), Reference track, Files.
- Formát: čárka jako oddělovač, tečka v číslech, řádky CRLF, uvozovky podle RFC 4180.
- Nová crate `export` bez závislostí (jen `tb-core`). CSV je pár řádků, knihovna `csv`
  by jen přidala velikost. Poznámky k záběru (`LoggedTake::notes`) se přesunuly z appky do
  `tb-core`, ať log a export píšou totéž.
- Ověřeno na kopii skutečného logu (`Test Takeboard playlist`, 12 záběrů): BOM, hlavička,
  TC, délky a místní čas sedí.

### Jak to funguje

- Server běží v procesu appky. Appka mu při každé změně pošle stav pro web (JSON): displej
  po přepočtu posunu, štítek, session, referenční stopu, přehrávaný záběr a posledních 10
  záběrů bez skrytých a vrácených (Undo). Cesta k logu, seznam stop ani nic k úpravě se
  neposílá.
- **Heartbeat jde celou cestou:** agent tiká každých 50 ms, appka z toho nejvýš každých
  90 ms udělá heartbeat pro okna i web. Server ho jen přepošle (zpráva `1`). Když se zasekne
  agent, appka nebo síť, heartbeat nepřijde a stránka po 300 ms zešedne bez čísla, REC
  a textu, po 2 s ukáže „Connection lost“. Server sám žádný heartbeat nevymýšlí.
- Každý klient drží jen poslední stav (`tokio::sync::watch`). Pomalý klient nic nezdrží;
  když 2 s nepřijme zprávu, server ho odpojí a stránka se znovu připojí.
- Stránka se po výpadku připojuje každých 500 ms a hned dostane celý stav.
- **Wake lock:** stránka zkusí Screen Wake Lock. Když ho prohlížeč nedá (přes `http://`
  v síti nejspíš nedá, viz Otevřené), dole ukáže „Keep the screen on: Settings → Display &
  Brightness → Auto-Lock → Never“.
- Soubory stránky jsou zabalené v binárce (`include_bytes!`), logo a ikony se berou přímo
  z `assets/brand/`.

### Review Codexu

- **P1, čerstvost stavu pro nového klienta:** stránka otevřená (nebo obnovená) až po
  zaseknutí agenta dostala poslední stav a brala ho 300 ms za platný. Oprava: za důkaz,
  že stav platí, se bere jen heartbeat, ne zpráva se stavem. Stránka i okna na Macu začínají
  šedé a ožijí až s prvním heartbeatem (do 90 ms). Stejná slabina byla v oknech na Macu
  (nové okno po `get_state`), opraveno taky. Nový test serveru: stránka otevřená po
  zastavení heartbeatů dostane stav, ale žádný heartbeat.
- **P1, zpožděný heartbeat:** heartbeat, který uvízl ve frontě sítě, po obnovení sítě
  rozsvítil starý stav. Oprava: heartbeat nese čas ticku agenta (ms od startu appky).
  Stránka i okna porovnají jeho příchod se svými hodinami; nejmenší rozdíl je základ
  (přenos a posun hodin), heartbeat o víc než 300 ms pozdější než základ se nebere. Základ
  smí růst o 0,1 ms za sekundu, aby nevadilo, že hodiny iPadu a Macu jdou trochu jinak.
  Appka navíc zahodí heartbeat, který k ní dorazil o víc než 300 ms později (appka se
  zasekla). Testy: appka (pozdní heartbeat se nepošle dál), server (heartbeat nese čas).
  Logika na stránce je bez Node netestovatelná; ručně ověřeno v prohlížeči: zpožděný
  heartbeat (o 1 s) displej nerozsvítí, včasný ano.
- **P2, letní čas v CSV:** export bral jedno časové pásmo pro všechny záběry, takže letní
  záběr exportovaný v zimě měl čas o hodinu jinak. Oprava: okno pošle pásmo platné
  v okamžiku každého záběru, test s letním a zimním záběrem.

## Lehkost: měření

Mac mini (Apple Silicon), release build, Pro Tools neběží (displej „Pro Tools not connected“),
otevřená obě okna, 20 s v klidu. CPU je čas procesoru za 20 s, v závorce podíl jednoho jádra.

| | Před (fáze 3) | Po |
| --- | --- | --- |
| Velikost `takeboard` | 16,2 MB | **8,0 MB** (s webovým serverem a QR) |
| RAM appky (RSS) | 111 MB | 109 MB |
| CPU appky v klidu | 0,46 s (2,3 %) | 0,37 s (1,8 %) |
| CPU obou webview (WebContent) v klidu | 0,32 s (1,6 %) | 0,16 s (0,8 %) |
| CPU appky se 3 připojenými stránkami | – | 0,17 s (0,9 %) |

Velikost po krocích: LTO + `codegen-units = 1` + `strip` → 10,2 MB, `opt-level = "s"` →
8,0 MB, CPU beze změny. Většinu RAM (~110 MB) bere WebKit uvnitř Tauri, ne náš kód. Další
procesy WebKitu (GPU, Networking, dva WebContent) mají dohromady asi 130 MB a ty patří
systému.

Co se změnilo kvůli lehkosti:

- Release profil ve workspace: `opt-level = "s"`, `lto`, `codegen-units = 1`, `strip`.
  `panic` zůstává `unwind`.
- Heartbeat do oken nejvýš každých 90 ms místo 50 ms (polovina IPC do obou webview).
- Watchdog v oknech kontroluje každých 100 ms místo 50 ms (zešednutí po 300–400 ms).
- Take window přepisuje text jen při změně (tick 250 ms dřív překresloval i mezi záběry).
- **Kurzor se během REC nečte** (dřív 4× za sekundu `GetTimelineSelection` i při nahrávání).
  Pro Tools tak při nahrávání dostává méně dotazů. Totéž platí, když REC nejde ověřit.
- Stránka iPadu překresluje jen změněné texty a seznam záběrů jen při jeho změně. Žádné
  animace ani knihovny.

Co se neměnilo (pravidlo 1 a zpoždění REC): transport každých 100 ms, tick displeje 50 ms.

## Nové závislosti a proč

| Crate | Proč |
| --- | --- |
| `axum` (0.8, bez výchozích features, jen `http1`, `tokio`, `ws`) | webový displej (bible, preferovaná knihovna); už byl ve stromu přes `tonic`, přibyl jen WebSocket (`tokio-tungstenite`, `sha1`, `rand`) |
| `futures-util` (bez výchozích features) | rozdělení WebSocketu na čtení a zápis; už byl ve stromu |
| `qrcode` (0.14, bez výchozích features, jen `svg`) | QR kód (bible); bez dalších závislostí |
| `export` (vlastní crate) | export CSV, bez dalších závislostí |
| `tokio-tungstenite` (jen dev) | WebSocket klient v testech serveru; stejná verze jako v `axum` |

Nic se neinstalovalo do systému. `cargo bloat` se nepoužil (není nainstalovaný).

## Odchylky od zadání a bible

1. **Heartbeat** chodí nejvýš každých 90 ms (zadání: aspoň každých 100 ms), ne zvlášť
   každých 100 ms ze serveru: musí přestat, když se zasekne agent nebo appka.
2. **Na iPadu se neukazují skryté a vrácené záběry.** Bible říká jen „posledních 10 záběrů“.
   Skrytý záběr zvukař vyřadil, proto ho nevidí ani lidi v sále.
3. **QR kód** míří na `http://<jméno>.local:8710/` (bible), IP adresa je pod ním jako text.
   Když jméno nejde zjistit, QR míří na IP adresu.
4. **Sloupce seznamu na iPadu** (rozhodnutí Juraje, 30. 11. 2026): Take, Length, Work,
   Movement, Bars, Notes, jako na desktopu, ale bez TC start a TC end. Poznámky se tedy
   ukazují i v síti. Seznam se dá posouvat, hlavička zůstává nahoře.
5. **Jen CSV** (Juraj, 30. 11. 2026). Bible má CSV, Excel a PDF a exporty patřily do
   fáze 5. Excel a PDF se nedělají, `rust_xlsxwriter` ani PDF knihovna nepřibyly.
6. **Bez přihlášení:** stránku může otevřít kdokoli v téže síti. Vidí jen číslo, štítky, poznámky
   a délky, nic nezmění. Bible přihlášení nezmiňuje.

## Test na reálném Pro Tools a iPadu (dělá Juraj)

| Bod `phase-4.md` | Výsledek |
| --- | --- |
| 1. QR kód → Safari na iPadu | ověřeno (Juraj, 30. 11. 2026) |
| 2. 3 záběry: REC a číslo zároveň s Macem, seznam | ověřeno |
| 3. Wi-Fi na iPadu vypnout a zapnout | ověřeno |
| 4. Ukončení appky | ověřeno v prohlížeči na Macu: „Connection lost“, po novém spuštění se stránka sama připojila |
| 5. Dva prohlížeče, jeden `?mode=number` | ověřeno v prohlížeči na Macu (3 stránky najednou), iPad spolu s Macem v bodech 1–3 |
| 6. iPad 15 minut bez uspání | ověřeno (v pořádku) |
| 7. CPU a paměť v Monitoru aktivity | neměřeno při REC (Juraj měl spuštěnou spoustu jiných věcí); hodnoty v klidu jsou výše |
| Export CSV s Pro Tools | ověřeno (Juraj, 30. 11. 2026): soubor je ve složce session vedle `.ptx` |

## Otevřené

- **Screen Wake Lock přes `http://`:** API nejspíš chce zabezpečený kontext (https). Ověřit
  na iPadu. Když nefunguje, zůstane nápověda k Automatickému zamknutí. HTTPS v lokální síti
  by potřebovalo certifikát, který iPad nezná; to je na rozhodnutí.
- macOS se při prvním spuštění zeptá, jestli může TakeBoard do lokální sítě. Bez povolení
  iPad stránku neotevře.
- **CSV v českém Excelu:** český Excel čeká středník. CSV s čárkou otevře dvojklikem do
  jednoho sloupce; správně ho načte Data → Z textu/CSV, Numbers ho otevře rovnou. Kdyby to
  vadilo, dá se přepnout na středník (pak ale délku zapsat s desetinnou čárkou).
- **Export po zavření Pro Tools:** bez otevřené session je tlačítko šedé (log je zavřený).
  Na konci dne je potřeba exportovat před zavřením session. Dá se doplnit export
  poslední session.
- Ve fázi 3 otevřené body trvají (zabití appky během REC, session, která nezačíná v nule,
  globální zkratka, provizorní ikona, ruční Delete, posun při změně reference).
- Návrh na později, ne v kódu: když chce jen iPad (bez oken na Macu), dá se okno Take
  schovat a ušetřit jeden WebContent proces (~35 MB).
