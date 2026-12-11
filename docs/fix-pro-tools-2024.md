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

Nové závislosti žádné.

## Ověřeno

Kód nešel přeložit v cloudovém prostředí, kde vznikl, protože tam není `proto/PTSL.proto`.
Překlad, testy a DMG je potřeba udělat na Macu:

```sh
cargo test -p ptsl -p agent
scripts/build-dmg.sh
```

## Otevřené

- Ověřit na Pro Tools 2024.10.1 (Intel): připojení, session, REC, číslo záběru.
  Spustit z Terminálu s `TAKEBOARD_LOG=info`. Řádek `connected to Pro Tools` ukáže verzi
  hosta, verzi v hlavičce a RPC. Při chybě řádek `cannot connect to Pro Tools: …` ukáže důvod.
