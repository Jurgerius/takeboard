# TakeBoard

Číslo záběru a REC z Pro Tools ve vlastním okně a na iPadu, log záběrů a export pro režii.

- Zadání: [bible projektu](https://claude.ai/artifact/Vwd4U8wS8J1nPLSvJU1Y2r)
- Pravidla pro Claude Code: `CLAUDE.md`
- Pravidla pro Codex (review PR): `AGENTS.md`, `docs/REVIEW_CHECKLIST.md`
- Aktuální fáze: `docs/phase-3.md`

## Než začneš

1. Do `proto/` zkopíruj `PTSL.proto` z Pro Tools Scripting SDK (developer.avid.com).
   Soubor je důvěrný a do gitu se necommituje.
2. Nainstaluj Rust (`rustup`).
3. V Claude Code: „Přečti CLAUDE.md a docs/phase-1.md a začni fází 1.“

## tb-probe (fáze 1)

```
cargo run -p tb-probe -- version        # verze PTSL hosta a capabilities
cargo run -p tb-probe -- session        # název, cesta, sample rate, TC
cargo run -p tb-probe -- tracks         # stopy a record enable
cargo run -p tb-probe -- watch          # stav transportu každých 100 ms, Ctrl+C = statistika latence
cargo run -p tb-probe -- watch --unary  # totéž přes unary RPC
cargo run -p tb-probe -- events         # události (Pro Tools 2025.06+)
cargo run -p tb-probe -- files          # sleduje Audio Files, REC start/stop, BWF TC a délka
cargo run -p tb-probe -- raw GetRecordMode   # libovolný povolený (čtecí) příkaz
```

`tb-probe` posílá jen čtecí příkazy z allowlistu, do Pro Tools nic nezapisuje.

## tb-agent (fáze 2)

```
cargo run -p agent --bin tb-agent -- --ref Decca   # číslo záběru, REC a log záběrů
```

Vypisuje, co by ukázal displej (číslo, REC, zešednutí, varování), a po každém záběru jeho
záznam (číslo, TC start a konec, délka, soubory). Ctrl+C vypíše log celého běhu.

## TakeBoard appka (fáze 3)

```
cargo run -p app
```

Otevře plovoucí okno se záběrem a hlavní okno s logem. Log se ukládá do
`<složka session>/TakeBoard/takes.sqlite`.
