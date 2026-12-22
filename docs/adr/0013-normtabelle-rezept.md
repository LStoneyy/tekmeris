# 0013 – Feste Normtabelle im Rezept für Rechnungspositionen

Status: angenommen

## Kontext
Rechnungspositionen und Pflichtangaben brauchen verlässliche Normverweise. Wählte das Modell die einschlägigen Normen selbst, blieben Lücken.

## Entscheidung
Das Rezept wählt relevante Norms aus einer festen Tabelle nach Leistungsart, Kunde und Steuerstatus. Es ruft deren Text ab und das Modell leitet nur Positionen und zwingende Details aus diesen Passagen ab. Jeder Eintrag ohne gültigen Verweis wird verworfen.

## Folgen
- Zuverlässige Verweise für abgedeckte Fälle
- Dünnere Antworten für Fälle außerhalb der Tabelle
- Tabelle muss bei Gesetzesänderungen gepflegt werden
- Das Ergebnis ist keine Rechts- oder Steuerberatung und sagt das auch
