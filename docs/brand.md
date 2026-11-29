# TakeBoard: logo a ikona

Vybráno 29. 11. 2026.

## Wordmark

Červená tečka REC, za ní **Take** tučně a *Board* obyčejně v šedé.

- `assets/brand/takeboard-wordmark.svg` pro světlé pozadí
- `assets/brand/takeboard-wordmark-dark.svg` pro tmavé pozadí (používá se v hlavičce okna s logem: `crates/app/ui/wordmark-dark.svg`)

Písmo je Source Sans Pro (Bold / Regular, SIL Open Font License). Text je převedený na křivky,
takže SVG nezávisí na nainstalovaných fontech.

## Ikona

Tmavý zaoblený čtverec, velký červený kruh (REC) a bílé geometrické „T“ uprostřed.
Mřížka macOS: plátno 1024, čtverec 824 odsazený o 100.

- `assets/brand/takeboard-icon.svg`, `icon-1024.png`
- `assets/brand/favicon-32.png` a `icon-180.png` (apple-touch-icon) pro webový displej na iPadu
- `crates/app/icons/` (32, 128, 128@2x, `icon.png`, `icon.icns`) pro Tauri

## Barvy

| Token | Hodnota | Použití |
| --- | --- | --- |
| REC red | `#d92b2b` | tečka, kruh v ikoně; stejná jako `--rec` v `style.css` |
| Ink | `#1d1d1f` | „Take“ na světlém, pozadí ikony |
| Paper | `#ffffff` | „Take“ na tmavém, „T“ v ikoně |
| Grey | `#8e8e93` | „Board“ |

## Úpravy

Všechno se generuje z `assets/brand/build_brand.py` (potřebuje Python, `fonttools`, `Pillow`,
macOS `iconutil` a Source Sans Pro v `/Library/Fonts`):

```bash
python3 assets/brand/build_brand.py
```

Soubory needituj ručně, uprav skript a spusť ho znovu.
