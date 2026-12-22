# 0014 – Lange Zeitgrenze für ungestreamte Modellanfragen

Status: angenommen

## Kontext
Lokale Reasoning-Modelle brauchen Minuten für lange strukturierte Antworten und senden nichts, bis sie fertig sind. Ungestreamte Anfragen brauchen andere Timeouts als gestreamte.

## Entscheidung
Ungestreamte Anfragen dürfen bis zu zehn Minuten dauern und nutzen eine Verbindung ohne Idle-Limit. Gestreamte Anfragen behalten ein Idle-Limit von zwei Minuten.

## Folgen
- Rezepte überstehen langsame Modelle
- Hängende ungestreamte Anfragen werden spät bemerkt
