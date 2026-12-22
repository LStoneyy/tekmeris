# 0009 – Typst als Bibliothek, ohne Netz und ohne Touying

Status: angenommen

## Kontext
Der Plan sah Typst mit dem Folienpaket Touying vor. Pakete lädt Typst zur Laufzeit aus dem Netz, Tekmeris soll aber ohne Netz arbeiten.

## Entscheidung
Typst wird als Bibliothek eingebunden (SVG-Vorschau, PDF-Export). Pakete werden nicht zur Laufzeit heruntergeladen, deshalb ist das Touying-Slide-Paket aus dem Plan nicht verfügbar. Folien werden stattdessen als Beamer oder .pptx produziert.

## Folgen
- Offline-Funktionalität und ohne externe Programme
- Typst-Dokumente sind auf die Standardbibliothek beschränkt
- Folien gibt es nur als Beamer oder .pptx
