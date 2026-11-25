# Fáze 1 – report

Stav: **hotovo.** Kód je hotový a 22.–23. 11. 2026 proběhl test na reálném Pro Tools 2025.06.0
(Mac mini, testovací session 48 kHz, 25 fps) podle `docs/phase-1.md`.

## Co je hotové

| Úkol z `phase-1.md` | Stav |
| --- | --- |
| 1. Workspace (`crates/*`, `rust-toolchain.toml` stable, fmt, clippy bez varování) | hotovo |
| 2. Crate `ptsl` (build.rs, `Client::connect`, `send` s allowlistem, `HostCapabilities`, typované odpovědi s aliasy) | hotovo |
| 3. Bin `tb-probe` (`version`, `session`, `tracks`, `watch`, `events`, `files` + navíc `raw`) | hotovo, otestováno proti Pro Tools 2025.06 |
| 4. Parser názvů s fixtures | hotovo, fixtures podle skutečných názvů (`verified=yes`) |
| 5. Čtení BWF (`fmt`, `bext`, `data`, RIFF i RF64) bez audio knihovny | hotovo |

Testy: `cargo test --workspace`, z toho 9 end-to-end testů klienta proti falešnému
PTSL gRPC serveru v procesu: registrace a `session_id` v hlavičce, streaming i unary RPC, staré
i nové názvy enumů, starý host bez minor verze, fallback verze klienta, timeout, chybový status,
stream událostí. Navíc ruční test proti Pro Tools 2025.06 (níže).

### Jak je vynucený allowlist (tvrdé pravidlo 2)

- Vygenerovaný gRPC klient je v `ptsl` privátní (`pub(crate) mod pb`), jiný crate se k němu nedostane.
- `Client::send` bere jen typ `Command`, který jde vytvořit jen přes kontrolu allowlistu
  (`Command::new` / `Command::from_name`) nebo z předem daných konstant.
- Pravidlo: `RegisterConnection`, `GetPTSLVersion`, `HostReadyCheck`, `SubscribeToEvents`,
  `PollEvents`, `UnsubscribeFromEvents` a cokoli začínající `Get` (s prefixem `CId_` i bez).
  Test projde celý enum příkazů z proto a ověří, že nic povoleného nezačíná na
  Set/Create/Delete/Clear/Toggle/Rename/Save/Close/Open. Všech 43 `Get*` příkazů v SDK 2026.11 jen čte.

### Stav REC (tvrdé pravidlo 1)

`TransportState::rec_state()` vrací `Recording` / `NotRecording` / `Unknown`. `Recording` jsou
jen `…TransportRecording` a `…TransportRecordingHalfSpeed`. Neznámá hodnota, chybějící pole
i `TState_Unknown` dávají `Unknown`, nikdy poslední známý stav. `tb-probe watch` při chybě volání
vypíše `CONNECTION LOST / UNKNOWN` a po 10 chybách v řadě se zkusí znovu zaregistrovat.

### Aliasy enumů

prost vygeneruje pro každé číslo jen jednu Rust variantu, takže `build.rs` z proto vytáhne
tabulku všech názvů včetně aliasů (`enum_aliases.rs` v `OUT_DIR`). JSON parser podle ní přijme
`TS_TransportRecording` i `TState_TransportRecording`, číslo i neznámý text (ten se uloží jako
`Unknown`, nepadá se). Do požadavků se píše nejstarší název, kterému rozumí každý host.
Tabulka se generuje při buildu a necommituje se. Navíc je v `enums.rs` malá ruční tabulka
`HOST_ALIASES` pro názvy, které host posílá, ale proto je nezná: Pro Tools 2025.06 vrací
v `GetTrackList` u atributů stopy holé `"None"` místo `TAState_None`. Z proto se nic nekopíruje do zdrojáků:
dokumentace SDK se do vygenerovaného kódu nedostane (`disable_comments`).

## Naměřené hodnoty

| Co | Hodnota |
| --- | --- |
| Verze Pro Tools / PTSL hosta | Pro Tools 2025.06.0 |
| Verze klienta v hlavičce | 2026.11.0, host ji přijal, fallback nebyl potřeba |
| Připojení + `RegisterConnection` | 30 ms |
| Capabilities | události ano, `SessionOpened`/`SessionClosed` ano, `GetMediaFileInfo` ano; `TrackRecordEnabledStateChanged`, `TrackNameChanged`, `TrackDeleted` ne (náhrada dotazem) |
| `GetTransportState`, streaming RPC (2141 volání) | min 2,05 / avg 7,30 / p50 3,77 / p95 5,76 / p99 30,4 / max 1938 ms |
| `GetTransportState`, unary RPC (305 volání) | min 3,04 / avg 5,82 / p50 4,64 / p95 6,24 / p99 25,6 / max 229 ms |
| Odhad nejhoršího zachycení REC (interval 100 ms + p95) | ~106 ms, cíl < 200 ms splněn |
| Soubor vzniká vůči REC | soubor vzniká **dřív**, než PTSL hlásí `Recording`, obvykle o 80–150 ms. V QuickPunch vzniká už při startu Play (v testu 760 ms před punch-in) |
| FSEvents hlásí nový soubor | 0–330 ms po jeho vzniku (birth time) |
| TimeReference zapsaný hned při vzniku souboru? | ano, hlavička 16 KB s `bext` je tam od začátku |
| Hlavička (`data` size) průběžně, nebo až po stopu? | až po stopu (během nahrávání 0 snímků) |
| Konečný TimeReference a délka vs. `GetMediaFileInfo` | shoda u všech záběrů |
| 20 záběrů na 4 stopách (bod 7) | 23× REC, na každé stopě 22 souborů, čísla po jedné bez mezer. REC je o jeden víc, protože dva punch-iny v jednom průchodu QuickPunch daly jeden soubor (viz QuickPunch níže) |
| Je potřeba PTSL v Pro Tools zapínat v nastavení? | ne, na Pro Tools 2025.06 fungoval bez jakéhokoli nastavení |

Rozhodnutí: agent bude volat přes **streaming RPC** (stejně jako C++ SDK). Typické hodnoty má
o něco lepší než unary. Odlehlé hodnoty mají oba způsoby podobné, unary má jen méně vzorků.

### Chování transportu

- Start REC: `Stopped` → `IsCued` (~100 ms) → `Recording`.
- Stop: `Recording` → `IsStopping` → `Stopped`. **Rozhodnutí: REC se ukazuje až do `Stopped`**,
  `IsStopping` se počítá jako REC. Výjimka: punch-out během přehrávání jde rovnou
  `Recording` → `Playing`.
- Punch in/out během přehrávání: `Playing` ↔ `Recording`.
- Pro Tools při otevírání session odpovídá až ~2 s nebo volání vyprší, po restartu dává
  „connection refused“. `tb-probe` ukázal `UNKNOWN` a sám se znovu připojil.
  **Pro fázi 2:** displej musí přejít na `Unknown`, když je poslední platná odpověď starší
  než ~300 ms, a nečekat na timeout volání.
- Host míchá staré a nové názvy enumů: `GetRecordMode` vrací staré `RM_*`, transport nové `TState_*`.

## Skutečné názvy souborů (body 1–6 testu)

| Situace | Předpoklad (bible) | Skutečnost |
| --- | --- | --- |
| Mono `Vn1`, záběry + falešný start | `Vn1_01.wav` … | `Vn1_NN.wav`, sedí. Falešný start 0,2–0,4 s vytvoří soubor a zvýší číslo |
| Stereo `Decca`, interleaved | `Decca_05.wav` | sedí: jeden soubor se 2 kanály (`Decca_09.wav`) |
| Stereo `Decca`, non-interleaved | `Decca_05.L.wav`, `Decca_05.R.wav` | sedí (`Decca_08.L.wav`, `.R.wav`) |
| Přepnutí non-interleaved → interleaved | – | číslování pokračuje (`Decca_08.L/.R` → `Decca_09`) |
| Nový playlist na `Vn1` | `Vn1.01_03.wav` | formát sedí, číslo **navazuje na stopu**: `Vn1_12` → `Vn1.01_14`, `_15` (13 si vzal nepovedený pokus před zavřením session) |
| Clear (Delete) souboru a další záběr | pokračuje číslování? | pokračuje, číslo se znovu nepoužije: smazán `_15`, další `_16` |
| Přejmenování stopy | nový název + pokračuje číslo? | **nepokračuje**: po přejmenování na `Vla` vznikne `Vla_01` |
| Víc stop najednou | stejné číslo na všech stopách | **ne nutně**: každý název má svůj čítač (`Decca_10`, `Vla_02`, `Vc_01`, `Cb_01` v jednom REC) |
| QuickPunch, jeden punch-in na průchod | bible: nepodporovat | číslování stejné jako v normálním režimu |
| QuickPunch, dva punch-iny v jednom průchodu Play | bible: nepodporovat | **jeden soubor a jedno číslo** pro oba punch-iny: `Vla_20.wav` má 5,09 s = celý průchod od Play, i když REC běžel 1,40 + 1,51 s |

Pro Tools tedy vede číslo záběru **podle názvu stopy/playlistu**. Z toho plyne pro fázi 2:

1. Číslo záběru se bere jen z **referenční stopy**. Jiné stopy můžou mít jiná čísla, i když
   se nahrávají současně.
2. Když soubor zmizí z disku (Clear/Delete), číslo na displeji **nesmí klesnout**. Mezi smazáním
   a dalším REC by jinak „nejnovější soubor“ ukázal starší číslo. Číslo se musí držet v logu.
3. Přejmenování referenční stopy během nahrávání TakeBoard zvlášť neřeší. **Rozhodnutí uživatele:**
   je to chyba zvukaře, kterou nesmí udělat.
4. Parser teď bere `Vn1.01` jako název. Fáze 2 musí playlist přiřadit ke stopě (`Vn1`) a na
   displeji může playlist ukázat jen jako doplňující údaj („Take 15 · playlist .01“).
5. Soubor se k REC přiřazuje podle **času vzniku souboru (birth time)** v okně kolem startu
   (≥ 1 s před `Recording`), ne podle pořadí událostí. FSEvents může soubor ohlásit před REC
   i po něm. `tb-probe files` přiřazuje podle času ohlášení, takže při krátkých pauzách
   (< ~1 s) mezi záběry přiřadil soubory k předchozímu záběru. Podle birth time sedí všech
   22 záběrů přesně. Probe jsem neopravoval, je to jen testovací nástroj.
6. **QuickPunch:** Pro Tools nahrává na pozadí celý průchod Play do jednoho souboru a punch-iny
   z něj dělají klipy. Několik punch-inů v jednom průchodu je tedy jeden záběr se stejným číslem,
   přestože PTSL hlásí několik REC. Displej i tak ukazuje pravdu (REC ano/ne, číslo souboru).
   **Rozhodnutí:** QuickPunch se podporuje a celý průchod je v logu jeden řádek (jeden záběr),
   bez varování „No file“ u dalších punch-inů. QuickPunch se dá poznat přes `GetRecordMode`.

## Co se zjistilo ze SDK (liší se od bible nebo v ní chybí)

1. **`GetPTSLVersion` vrací minor a revision až od Pro Tools 2025.06.** Starší hosté
   (2023.03–2024.x) hlásí jen rok. Detekce funkcí to zvládá (bez minor verze se zapne jen základ),
   ale 2023.03 a 2023.12 od sebe podle verze nerozlišíme. Pro základ to nevadí.
2. **`TrackRecordEnabledStateChanged` (a ostatní události stop) se odebírá pro každou stopu zvlášť**
   (`track_id` v `event_data_json`). Bible počítá s „armem referenční stopy“ přes události: stačí
   odebírat jen referenční stopu, ale po změně referenční stopy nebo přejmenování je potřeba odběr obnovit.
3. **`PollEvents` smí mít jen jedno aktivní spojení na PTSL session**, nové volání převezme proud
   a staré ukončí. V architektuře proto musí události číst jen agent, ne víc procesů se stejnou registrací.
4. **C++ klient z SDK posílá všechny příkazy přes streaming RPC** a čte průběžné zprávy
   (Queued → InProgress → Completed). `ptsl` to dělá stejně, unary je volitelný (`--unary`).
   Měření: oba jsou rychlé (p95 kolem 6 ms), agent použije streaming.
5. **Verze klienta v hlavičce.** C++ SDK posílá svou verzi (2026.11.0). Při nekompatibilitě host
   vrátí `SDK_VersionMismatch`, `ptsl` pak zkusí registraci znovu s verzí 2023.3.0.
   Pro Tools 2025.06 verzi 2026.11.0 přijal. Starší verze zatím ověřené nejsou.
6. **Staří hosté vracejí na `HostReadyCheck` prázdné tělo.** Pak platí, že status Completed = ready
   (stejně jako C++ SDK).
7. **Užitečné čtecí příkazy navíc,** které bible nezmiňuje: `GetRecordMode` (pozná QuickPunch),
   `GetSessionInterleavedState` (interleaved / non-interleaved, ovlivňuje názvy souborů)
   a `GetTrackPlaylists`. QuickPunch zakazovat není nutné, ale víc punch-inů v jednom průchodu
   dá jeden soubor (viz výše).
8. **Nahrávání v poloviční rychlosti** (`…RecordingHalfSpeed`) TakeBoard bere jako REC.
   V bibli to není, ale podle pravidla 1 je to správně.
9. **FSEvents hlásí i samotnou sledovanou složku** a nový soubor může přijít jako create, modify
   i rename. `watcher` proto za vznik souboru bere první výskyt cesty, která existuje.

## Rozhodnutí po testu (zapsaná v bibli 24. 11. 2026)

- REC svítí až do `Stopped`, `IsStopping` je ještě REC.
- Přejmenování referenční stopy během natáčení TakeBoard neřeší, je to chyba zvukaře.
- Číslo záběru nikdy neklesne kvůli smazanému souboru, drží se z logu.
- Soubor se k záběru páruje podle času vzniku souboru.
- Playlist (`Vn1.01`) patří ke stopě `Vn1`.
- QuickPunch se podporuje, víc punch-inů v jednom průchodu je jeden záběr (jeden řádek v logu).
- Když stav REC nejde ověřit (poslední platná odpověď starší než ~300 ms), displej zešedne bez čísla,
  REC i textu. Text (`Connection lost` ap.) se ukáže až po 2 s výpadku. Upravené i pravidlo 1 v `CLAUDE.md`.

## Nové závislosti a proč

| Crate | Proč |
| --- | --- |
| `tonic-prost`, `tonic-prost-build`, `prost-build`, `prost-types` | tonic 0.14 má prost integraci v samostatných crates; `prost-types` čte descriptor pro tabulku aliasů |
| `protoc-bin-vendored` | `protoc` bez instalace (CLAUDE.md) |
| `tokio-stream` | stream `PollEvents` a falešný server v testech |
| `thiserror` | chybové typy v knihovnách |
| `anyhow`, `clap`, `tracing-subscriber` | jen v `tb-probe` (chyby, CLI, logování) |

## Otevřené

- Neověřeno: jestli QuickPunch vytvoří a zase smaže soubor, když proběhne Play bez punch-inu.
- iPad: zkrátit limit heartbeatu (teď 3 s), řešit až ve fázi 4.
- Ověřit na co nejstarší dostupné verzi Pro Tools (cíl 2023.03): registraci, verzi v hlavičce,
  staré názvy enumů, náhradu za `GetMediaFileInfo` (čtení BWF).
- Cesty z `GetSessionPath` / `GetFileLocation` jsou na 2025.06 POSIX. Externí a síťové disky
  (cesty i FSEvents) zatím neověřené.
- AIFF soubory BWF reader nečte (jen WAV/BWF/RF64). Testovací session nahrávala do WAV.
