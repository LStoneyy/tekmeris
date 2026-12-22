# 0003 – Eine einzige Datenbankverbindung

Status: angenommen

## Kontext
Wir verwenden SQLite mit einer Vektor-Erweiterung. Hintergrundaufträge und die API schreiben gleichzeitig in die Datenbank.

## Entscheidung
Der Connection-Pool enthält genau eine Verbindung. Jeder Zugriff wird serialisiert.

## Folgen
- Keine Lock-Fehler
- Verhalten leicht nachvollziehbar
- Lange Schreibvorgänge blockieren Lesevorgänge
- Für ein Werkzeug mit einem Nutzer ausreichend
