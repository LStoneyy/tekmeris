# 0015 – Antworten der Rezepte an ein Schema gebunden

Status: angenommen

## Kontext
Mit nur „antworte in JSON" erfand ein lokales Modell seine eigene Struktur.

## Entscheidung
Rezept-Decisionen senden das JSON-Schema als Response-Format, wenn das Modell es unterstützt. Das Schema wird im Prompt angezeigt. Bei Ablehnung fällt das System auf einen Request ohne Response-Format zurück.

## Folgen
- Stabile Struktur bei unterstützenden Servern
- Schemas müssen vollständig sein und ohne Zusatzfelder
- Server ohne Schema-Unterstützung verlassen sich auf den Prompt
