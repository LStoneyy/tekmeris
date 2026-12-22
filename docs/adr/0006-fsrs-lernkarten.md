# 0006 – Eigene Umsetzung von FSRS für Lernkarten

Status: angenommen

## Kontext
Der Scheduling-Algorithmus FSRS (Free Spaced Repetition Scheduler) ist zentral für die Lernkartenfunktion. Wir könnten eine Abhängigkeit verwenden oder ihn selbst implementieren.

## Entscheidung
Wir implementieren den Algorithmus im Core-Crate selbst statt eine Abhängigkeit zu ziehen.

## Folgen
- Keine zusätzliche Abhängigkeit
- Getestet mit fixen Vektoren
- Parameter sind die Standardwerte, keine Anpassung je Nutzer
