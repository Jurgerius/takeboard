# Instalační DMG

```sh
scripts/build-dmg.sh
```

Vzniknou dvě DMG, jedno pro každý typ Macu (verze z `Cargo.toml`):

| Soubor | Pro Mac | Velikost (0.1.0) |
| --- | --- | --- |
| `target/dmg/TakeBoard-<verze>-apple-silicon.dmg` | M1 a novější | 2,5 MB |
| `target/dmg/TakeBoard-<verze>-intel.dmg` | Intel | 2,9 MB |

Který Mac to je: menu  → O tomto Macu → „Čip“ (Apple M…) = Apple Silicon, „Procesor“
(Intel) = Intel.

- Skript používá jen Cargo a nástroje, které jsou v macOS (`codesign`, `hdiutil`);
  `tauri-cli` není potřeba. Potřebuje Rust targety `aarch64-apple-darwin`
  a `x86_64-apple-darwin`.
- Od macOS 11. Release build s feature `custom-protocol`: UI je zabalené v binárce.
- Dvě DMG místo jednoho univerzálního (Juraj, 30. 11. 2026): univerzální appka má obě
  architektury, takže DMG mělo 5,2 MB. Komprese LZMA (zlib by dala o 30 % víc).
- Instalace: otevřít DMG a přetáhnout TakeBoard do Applications.
- **Podpis:** appka je podepsaná jen ad hoc, ne Apple Developer ID, a není notarizovaná.
  Na jiném Macu je při prvním spuštění potřeba pravé tlačítko → Otevřít (nebo Nastavení
  systému → Soukromí a zabezpečení → Přesto otevřít).
- Při prvním spuštění se macOS zeptá na přístup do lokální sítě (kvůli iPadům): povolit.

Ověřeno 30. 11. 2026: obě appky spuštěné z DMG (Intel přes Rosettu) běží a webový displej
odpovídá, podpis prošel `codesign --verify`.
