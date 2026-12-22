# 0011 – OfficeCLI als direkter Programmaufruf statt MCP

Status: angenommen

## Kontext
Der Plan nannte OfficeCLI als MCP-Tool mit Vorschau über Screenshot. Beides hätte dem Modell freie Befehle an ein Programm mit Dateizugriff erlaubt.

## Entscheidung
Der Kern ruft das Programm direkt mit einem festen Befehlssatz hinter einem Trait auf (create, batch, close, validate, view als SVG). Das Modell kann keine freien Befehle übergeben. Vorschauen sind die SVGs, die das Programm je Folie rendert, geprüft auf Script-Inhalte und mit strikter Content-Security-Policy bereitgestellt. Die Ausgabe als .docx ist nicht umgesetzt, .pptx schon.

## Folgen
- Kleine Angriffsfläche
- Keine MCP-Laufzeit nötig
- Weniger Möglichkeiten als freier Werkzeugzugriff
- Vorschauen hängen vom SVG-Renderer des Programms ab
