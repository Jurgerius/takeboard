# Oprava: připojení k Pro Tools starším než 2025.06

Hlášeno 11. 12. 2026: Intel Mac, Pro Tools 2024.10.1. TakeBoard session nevidí, pořád hlásí
`Pro Tools not connected`.

## Příčina (z rozboru kódu, na 2024.10 zatím neověřeno)

`Client::connect` posílal `HostReadyCheck` ještě před registrací, s verzí klienta 2026.11.0
v hlavičce. Záložní verze 2023.3.0 se zkoušela jen u `RegisterConnection`. Když starší host
odmítne novější verzi klienta už u `HostReadyCheck`, `host_ready()` chybu potichu převedl na
„not ready“. K registraci ani k záložní verzi se tak nikdy nedošlo a agent to každou sekundu
zkoušel znovu se stejným výsledkem. Mock v testech kontroloval verzi jen u `RegisterConnection`,
proto to testy nezachytily. Chyba připojení se navíc logovala jen na úrovni `debug`, takže
v appce (výchozí úroveň `warn`) nebyl vidět důvod.

## Co se změnilo

- `ptsl`: připojení (`HostReadyCheck` + `RegisterConnection`) se při `SDK_VersionMismatch`
  zopakuje celé s verzí 2023.3.0, ať host verzi odmítne u kteréhokoli příkazu.
- `ptsl`: když host nemá streaming RPC (gRPC `Unimplemented`), přepne se na unary RPC.
  Zatím nevíme, jestli to 2024.10 potřebuje. Pojistka nic nestojí.
- `ptsl`: `host_ready()` chybu příkazu vrací jako chybu, neschovává ji. Když `HostReadyCheck`
  selže jinak než na verzi (host ho nezná nebo neodpoví před registrací), rozhodne
  `RegisterConnection`. Odpověď „not ready“ (`is_host_ready: false`) dál připojení zastaví.
- `ptsl`: `Client::rpc_mode()` vrací RPC, které se po případném přepnutí skutečně používá.
  `tb-probe version` ho vypisuje.
- `agent`: chyba připojení se loguje na úrovni `warn`, jednou a znovu až při změně textu.
  Úspěšné připojení se loguje (`info`) s verzí hosta, verzí v hlavičce a RPC.
- Testy (mock PTSL server): mock teď odmítá příliš novou verzi klienta u všech příkazů a umí
  hosta bez streaming RPC, bez `HostReadyCheck` a hosta „not ready“. Nový test napodobuje
  Pro Tools 2024.10 (jen rok ve verzi, staré názvy enumů, prázdné tělo `HostReadyCheck`),
  se streamingem i bez něj.

- `agent`: opakující se problémy (chyba nebo neznámá hodnota `GetTransportState`, chyba
  `GetSessionPath` a `GetTrackList`) se logují jako `warn`, jednou a znovu až při změně.
  Displej totiž ukáže „Pro Tools not connected“ při jakémkoli 2s výpadku platného stavu
  transportu, i když je připojení v pořádku. Bez logu to od sebe nejde rozlišit.
  Otevření a zavření session se loguje (`info`) i s cestou k Audio Files.
- `app`: log se zapisuje i do `~/Library/Logs/TakeBoard/takeboard.log` (při velikosti nad 5 MB
  začne znovu). Výchozí úroveň je `warn`, pro `agent`, `ptsl` a appku `info`.
- CI: workflow `dmg` (GitHub Actions, macOS) spustí testy a postaví obě DMG. `PTSL.proto`
  bere ze secretů `PTSL_PROTO_B64` (+ `PTSL_PROTO_B64_2`), bzip2 + base64.

Nové závislosti žádné.

## Ověřeno

Kód nešel přeložit v cloudovém prostředí, kde vznikl, protože tam není `proto/PTSL.proto`.
Překlad, testy a DMG je potřeba udělat na Macu:

```sh
cargo test -p ptsl -p agent
scripts/build-dmg.sh
```

## Otevřené

- První DMG s opravou připojení na Pro Tools 2024.10.1 (Intel) pořád ukazuje
  „Pro Tools not connected“. Příčina zatím neznámá, další DMG přidává logování do souboru.
- Ověřit na Pro Tools 2024.10.1 (Intel): připojení, session, REC, číslo záběru, podle
  `~/Library/Logs/TakeBoard/takeboard.log`.
