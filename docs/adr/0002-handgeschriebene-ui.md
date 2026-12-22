# 0002 – Handgeschriebene UI-Bausteine

Status: angenommen

## Kontext
Der ursprüngliche Plan sah eine Komponentenbibliothek vor. Gebraucht wird nur eine Handvoll Bausteine.

## Entscheidung
Wir implementieren eine Handvoll eigener Primitives (Button, Dialog, Input, Label, Select, Tabs) mit Tailwind statt einer Komponentenbibliothek. Dies gibt uns volle Kontrolle über das Design und das Verhalten.

## Folgen
- Keine extra Abhängigkeiten
- Volle Kontrolle über die Implementierung
- Mehr eigener Code zu pflegen
- Barrierefreiheit müssen wir selbst sicherstellen
