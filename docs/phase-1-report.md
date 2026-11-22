# Fáze 1 – report (rozpracovaný)

Stav: **kód hotový, čeká se na test na reálném Pro Tools.** Části označené `TODO (test)` se vyplní
podle výstupu `tb-probe` z testu v `docs/phase-1.md`.

## Co je hotové

| Úkol z `phase-1.md` | Stav |
| --- | --- |
| 1. Workspace (`crates/*`, `rust-toolchain.toml` stable, fmt, clippy bez varování) | hotovo |
| 2. Crate `ptsl` (build.rs, `Client::connect`, `send` s allowlistem, `HostCapabilities`, typované odpovědi s aliasy) | hotovo |
| 3. Bin `tb-probe` (`version`, `session`, `tracks`, `watch`, `events`, `files` + navíc `raw`) | hotovo, netestováno proti Pro Tools |
| 4. Parser názvů s fixtures | hotovo, fixtures zatím neověřené (`verified=no`) |
| 5. Čtení BWF (`fmt`, `bext`, `data`, RIFF i RF64) bez audio knihovny | hotovo |

Testy: 59 testů (`cargo test --workspace`), z toho 9 end-to-end testů klienta proti falešnému
PTSL gRPC serveru v procesu: registrace a `session_id` v hlavičce, streaming i unary RPC, staré
i nové názvy enumů, starý host bez minor verze, fallback verze klienta, timeout, chybový status,
stream událostí. Proti skutečnému Pro Tools zatím nic neběželo (na tomto Macu Pro Tools neběží).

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
Tabulka se generuje při buildu a necommituje se. Z proto se nic nekopíruje do zdrojáků:
dokumentace SDK se do vygenerovaného kódu nedostane (`disable_comments`).

## Naměřené hodnoty

TODO (test): vyplnit z výstupu `tb-probe`.

| Co | Hodnota |
| --- | --- |
| Verze Pro Tools / PTSL hosta (`tb-probe version`) | |
| Verze klienta v hlavičce (proběhl fallback?) | |
| Latence `GetTransportState`, streaming RPC: min / avg / p95 / max | |
| Latence `GetTransportState`, unary RPC (`--unary`): min / avg / p95 / max | |
| Odhad nejhoršího zachycení REC (interval + p95), cíl < 200 ms | |
| Soubor vzniká po startu REC za … ms | |
| TimeReference zapsaný hned při vzniku souboru? | |
| Hlavička (`data` size) průběžně, nebo až po stopu? | |
| U 20 záběrů (bod 7) sedí číslo parseru se soubory? | |
| Je potřeba PTSL v Pro Tools zapínat v nastavení? | |

## Skutečné názvy souborů (body 1–6 testu)

TODO (test): doplnit podle `tb-probe files`, opravit `crates/watcher/tests/fixtures/file_names.csv`
(sloupec `verified=yes`) a tabulku v bibli.

| Situace | Předpoklad (bible) | Skutečnost |
| --- | --- | --- |
| Mono `Vn1`, 3 záběry + falešný start | `Vn1_01.wav` … | |
| Stereo `Decca`, interleaved | `Decca_05.wav` | |
| Stereo `Decca`, non-interleaved | `Decca_05.L.wav`, `Decca_05.R.wav` | |
| Nový playlist na `Vn1` | `Vn1.01_03.wav` | |
| Clear souboru a další záběr | pokračuje číslování? | |
| Přejmenování stopy | nový název + pokračuje číslo? | |
| QuickPunch | bible: nepodporovat | |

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
   Který je rychlejší, ukáže `tb-probe watch`.
5. **Verze klienta v hlavičce.** C++ SDK posílá svou verzi (2026.11.0). Při nekompatibilitě host
   vrátí `SDK_VersionMismatch`. Nevíme, jestli starý Pro Tools odmítne novějšího klienta:
   `ptsl` v tom případě zkusí registraci znovu s verzí 2023.3.0. Ověřit na nejstarší dostupné verzi.
6. **Staří hosté vracejí na `HostReadyCheck` prázdné tělo.** Pak platí, že status Completed = ready
   (stejně jako C++ SDK).
7. **Užitečné čtecí příkazy navíc,** které bible nezmiňuje: `GetRecordMode` (umí poznat QuickPunch,
   šlo by na něj upozornit místo „nepodporovat“ potichu), `GetSessionInterleavedState`
   (interleaved / non-interleaved, ovlivňuje názvy souborů) a `GetTrackPlaylists`. Zkusit
   `tb-probe raw GetRecordMode` a `tb-probe raw GetSessionInterleavedState` během testu.
8. **Nahrávání v poloviční rychlosti** (`…RecordingHalfSpeed`) TakeBoard bere jako REC.
   V bibli to není, ale podle pravidla 1 je to správně.
9. **FSEvents hlásí i samotnou sledovanou složku** a nový soubor může přijít jako create, modify
   i rename. `watcher` proto za vznik souboru bere první výskyt cesty, která existuje.

## Nové závislosti a proč

| Crate | Proč |
| --- | --- |
| `tonic-prost`, `tonic-prost-build`, `prost-build`, `prost-types` | tonic 0.14 má prost integraci v samostatných crates; `prost-types` čte descriptor pro tabulku aliasů |
| `protoc-bin-vendored` | `protoc` bez instalace (CLAUDE.md) |
| `tokio-stream` | stream `PollEvents` a falešný server v testech |
| `thiserror` | chybové typy v knihovnách |
| `anyhow`, `clap`, `tracing-subscriber` | jen v `tb-probe` (chyby, CLI, logování) |

## Otevřené

- Celý test na reálném Pro Tools (`docs/phase-1.md`, body 1–7) a vyplnění tabulek výše.
- Ověřit na co nejstarší dostupné verzi Pro Tools (cíl 2023.03): registraci, verzi v hlavičce, staré názvy enumů.
- Cesty z `GetSessionPath` / `GetFileLocation`: předpokládám POSIX (`/Users/...`); `tb-probe` umí
  i HFS tvar `Disk:Složka:soubor`, kdyby ho host vracel. Ověřit, hlavně u externích disků.
- Sledování složky na síťovém nebo externím disku (FSEvents nemusí fungovat všude).
- AIFF soubory BWF reader nečte (jen WAV/BWF/RF64). Ověřit, že testovací session nahrává do WAV.
