# Instalační DMG

```sh
scripts/build-dmg.sh
```

Vznikne `target/dmg/TakeBoard-<verze>.dmg` (verze z `Cargo.toml`). Skript používá jen Cargo
a nástroje, které jsou v macOS (`lipo`, `codesign`, `hdiutil`); `tauri-cli` není potřeba.

- Appka je univerzální: Apple Silicon i Intel, od macOS 11. Potřebuje Rust targety
  `aarch64-apple-darwin` a `x86_64-apple-darwin`.
- Release build s feature `custom-protocol`: UI je zabalené v binárce.
- Instalace: otevřít DMG a přetáhnout TakeBoard do Applications.
- **Podpis:** appka je podepsaná jen ad hoc, ne Apple Developer ID, a není notarizovaná.
  Na jiném Macu je při prvním spuštění potřeba pravé tlačítko → Otevřít (nebo Nastavení
  systému → Soukromí a zabezpečení → Přesto otevřít). Na Macu, kde se DMG postavilo, se
  appka spustí rovnou.
- Při prvním spuštění se macOS zeptá na přístup do lokální sítě (kvůli iPadům): povolit.

Naměřeno 30. 11. 2026 (verze 0.1.0): DMG 5,2 MB (komprese LZMA, se zlib 7,3 MB), appka
16 MB (univerzální binárka, obě architektury).
