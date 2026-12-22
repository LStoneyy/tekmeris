# 0001 – Einbettungen über einen externen Endpunkt

Status: angenommen

## Kontext
Der ursprüngliche Plan sah ein lokales Einbettungsmodell in der Anwendung vor. Das Laden lokal kostete jedoch mehrere GB Speicher und Festplatte auf der Workstation.

## Entscheidung
Einbettungen kommen von einem OpenAI-kompatiblen Endpunkt, den der Nutzer konfiguriert. Wir haben dies mit bge-m3 (1024 Dimensionen) getestet. Lokale Modelle bleiben eine optionale Build-Funktion, die standardmäßig ausgeschaltet ist. Ohne Einbettungsmodell läuft die Suche auf Volltext.

## Folgen
- Kleine Installation ohne große Abhängigkeiten
- Eine zusätzliche Einstellung für den Nutzer
- Vektoren müssen neu erstellt werden, wenn sich das Modell ändert
- Suchqualität hängt davon ab, dass der Endpunkt erreichbar ist
