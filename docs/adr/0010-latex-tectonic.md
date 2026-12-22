# 0010 – LaTeX über ein externes Tectonic

Status: angenommen

## Kontext
LaTeX lässt sich nicht sinnvoll als Bibliothek einbinden. Der Plan sah Tectonic mit biber vor.

## Entscheidung
LaTeX wird von einem externen Tectonic-Programm hinter einem Trait kompiliert. Der Prozess wird ohne Shell gestartet, mit geleerten Umgebungsvariablen, in einem temporären Arbeitsverzeichnis, im Untrusted-Modus, mit Timeout und Output-Limit. Die Bibliographie nutzt biblatex mit dem bibtex-Backend statt biber, da biber ein weiteres Programm wäre.

## Folgen
- Erste Kompilierung lädt Pakete in ein Cache-Verzeichnis
- Ohne Tectonic werden LaTeX-Funktionen als nicht verfügbar angezeigt
- Funktionen, die biber voraussetzen, fehlen
