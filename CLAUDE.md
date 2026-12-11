# TakeBoard

Appka pro nahrávání klasické hudby v Pro Tools: ukazuje aktuální číslo záběru a stav REC
v plovoucím okně na Macu a na iPadu v síti (webová stránka), vede log záběrů
a exportuje ho do CSV.

Kompletní zadání (bible): https://claude.ai/artifact/Vwd4U8wS8J1nPLSvJU1Y2r
Při nejasnosti platí bible. Když se s ní kód rozchází, řekni to a nic nevymýšlej.

## Jak pracovat

- Pracuj po fázích. Aktuální fáze je popsaná v `docs/phase-<n>.md`.
- Na konci fáze napiš `docs/phase-<n>-report.md`: co je hotové, co se naměřilo, co zůstává otevřené.
- Kód, identifikátory, komentáře a texty v rozhraní jsou anglicky. Reporty a dokumentace česky.
- Logo a ikona: `docs/brand.md`, soubory v `assets/brand/` (generuje `build_brand.py`). Používej je na všech
  plochách (okna appky, webový displej, exporty), nevymýšlej jiné.
- Mac first (macOS arm64 i x86_64). Windows zatím ne, ale v jádře nepoužívej nic jen pro Mac, pokud to jde jinak.
- Každá fáze jde do `main` přes pull request. Review dělá Codex podle `AGENTS.md` a
  `docs/REVIEW_CHECKLIST.md` (Juraj ho spustí komentářem `@codex review`). Na každý nález Codexu
  odpověz opravou nebo zdůvodněním. Merguje Juraj.

## Tvrdá pravidla

1. **TakeBoard nesmí ukázat REC, když se nenahrává, ani naopak.** Když stav nejde ověřit
   (výpadek PTSL, agenta nebo sítě, poslední platná odpověď starší než ~300 ms), stav je `Unknown`
   a displej zešedne bez čísla, REC i textu. Když výpadek trvá déle než 2 s, ukáže se text
   (`Connection lost`, `Pro Tools not connected`). Nikdy neukazuj poslední známý stav.
2. **Vůči Pro Tools jen čteme.** Do PTSL se smí posílat jen příkazy z allowlistu v kódu:
   `RegisterConnection`, `GetPTSLVersion`, `HostReadyCheck`, `Get*` a `SubscribeToEvents` /
   `PollEvents` / `UnsubscribeFromEvents`. Nic, co mění session, transport ani stopy.
   Allowlist musí být vynucený v klientovi, ne jen konvencí.
3. **`proto/PTSL.proto` je důvěrný soubor Avid SDK.** Nikdy ho necommituj (je v `.gitignore`),
   nekopíruj jeho obsah do jiných souborů, issue ani dokumentace a nepublikuj ho. Repozitář je od 11. 12. 2026
   **veřejný** (GitHub Actions na macOS zdarma), takže tohle platí o to víc. Workflow `dmg` bere soubor jen ze secretů.
4. **Číslo záběru = přípona nejnovějšího souboru na referenční stopě.** Markery appka nečte ani nevkládá.
   Jediná výjimka: zvukař může nastavit číslo příštího záběru (posun pro celou session). Číslo ze
   jména souboru se pak ukazuje a loguje vedle („file 49“) a nikdy se neztratí.

## PTSL v kostce

- gRPC server Pro Tools na `localhost:31416`, jen lokálně (vzdálené připojení nepodporuje).
- Jediné RPC: `PTSL.SendGrpcRequest(Request) -> Response` a `PTSL.SendGrpcStreamingRequest(Request) -> stream Response`.
- `Request { header: RequestHeader { command, version, version_minor, version_revision, session_id, … }, request_body_json }`.
- `Response { header: ResponseHeader { command, status: TaskStatus, … }, response_body_json, response_error_json }`.
- Před prvním příkazem `RegisterConnection` (`company_name`, `application_name`), vrátí `session_id`
  (PTSL session, ne session Pro Tools), který se pak posílá v hlavičce.
- Rust klienta generuj z `proto/PTSL.proto` přes `tonic-build`. Nespoléhej na systémový `protoc`
  (použij `protoc-bin-vendored` nebo `protox`), ať jde projekt sestavit na čistém Macu.

## Kompatibilita s verzemi Pro Tools

Cíl: co nejstarší i nejnovější Pro Tools zároveň.

- **Minimum: Pro Tools 2023.03** (od ní existuje `RegisterConnection`; 2022.12 používala jiné ověření, které bylo odstraněno).
- Hned po připojení zavolej `GetPTSLVersion` a podle verze hosta zapni volitelné funkce. Nikdy nepředpokládej novou funkci bez kontroly verze.
- Základ musí fungovat na minimální verzi: `GetTransportState`, `GetSessionName`, `GetSessionPath`,
  `GetSessionSampleRate`, `GetSessionTimeCodeRate`, `GetSessionStartTime`, `GetTrackList`.
- Volitelné, s náhradním řešením:
  | Funkce | Od verze PT | Náhrada na starší verzi |
  | --- | --- | --- |
  | Události `SessionOpened` / `SessionClosed` | 2025.06 | dotaz `GetSessionName` / `GetSessionPath` každou 1 s |
  | Událost `TrackRecordEnabledStateChanged` | 2025.10 | dotaz `GetTrackList` (`is_record_enabled`) každou 1 s |
  | Události `TrackNameChanged`, `TrackDeleted` | 2025.12 / 2026.04 | dotaz `GetTrackList` |
  | `GetMediaFileInfo` (timestamp, délka) | 2025.06 | čtení BWF `bext` TimeReference a délky přímo z WAV |
- **Aliasy enumů:** v Pro Tools 2025.06 se přejmenovaly hodnoty enumů (např. `TS_TransportRecording` → `TState_TransportRecording`)
  a příkazy dostaly prefix `CId_`. Číselné hodnoty zůstaly stejné. Parser JSON odpovědí musí přijímat
  staré i nové názvy; testy musí pokrývat obě varianty.
- Neznámé hodnoty a pole v JSON odpovědích ignoruj (forward compatibility), nikdy kvůli nim nepadej.

## Cílová struktura workspace

| Crate | Úkol |
| --- | --- |
| `ptsl` | klient PTSL vygenerovaný z `proto/PTSL.proto`, allowlist příkazů, detekce verze |
| `watcher` | sledování složky Audio Files, parser názvů souborů, čtení BWF |
| `agent` | běží u Pro Tools, spojuje `ptsl` a `watcher`, vysílá události (WebSocket) |
| `tb-core` | logika záběrů, log v SQLite, nastavení session (`core` je v Rustu vyhrazené jméno) |
| `server` | webový displej a WebSocket pro iPady |
| `export` | export CSV (Excel a PDF se nedělají) |
| `app` | Tauri aplikace: plovoucí okno, log, nastavení |

Crates zakládej postupně podle fází, ne všechny najednou.

## Knihovny (preferované)

`tokio`, `tonic` + `prost`, `serde` / `serde_json`, `tracing`, `notify`, `rusqlite`, `axum`, `tauri`.
CSV se píše bez knihovny. Novou závislost přidej jen s krátkým zdůvodněním v reportu fáze.
