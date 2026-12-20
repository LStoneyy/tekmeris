# Tekmeris

Tekmeris (von τεκμήριον, „sicherer Beweis“) ist ein Agent-Harness für Uni- und Rechtsdokumente. Es arbeitet ausschließlich mit lokal betriebenen LLMs und belegt jede Aussage mit einer Quelle.

## Was es können soll

- Literaturrecherche mit wörtlichen Zitaten, Seitenzahl und Literaturverzeichnis (Zotero, OpenAlex, Crossref)
- Lernen: Zusammenfassungen, Notizen, Quiz und Karteikarten mit FSRS
- Hausarbeiten, Handouts und Folien in LaTeX, Typst oder Office-Formaten
- Recherche zu Rechnungspositionen und Rechtsfragen mit Normverweisen

## Aufbau

- `crates/core` – Rust-Kern: API (Axum), Harness, Retrieval, Werkzeuge
- `crates/server` – Server-Binary für Docker
- `app/` – Tauri-2-App für macOS
- `web/` – SvelteKit-Frontend

Die Modelle laufen nicht in der App, sondern auf einem eigenen Rechner und werden über Ollama, LM Studio oder einen OpenAI-kompatiblen Endpunkt angesprochen.

## Status

Früh in der Entwicklung. Der Fahrplan steht in [PLAN.md](PLAN.md).

## Betrieb mit Docker

Der Server läuft als einzelner Container mit eingebautem Frontend.

```sh
cd docker
docker compose up -d --build
```

Zwei Variablen lassen sich über die Umgebung oder eine `.env` neben der
`compose.yaml` setzen: `TEKMERIS_TOKEN` (Zugangstoken) und `TEKMERIS_PORT`
(Port auf dem Host, Standard 8080).

Die Daten (SQLite-Datenbank, hochgeladene Dateien) liegen danach unter
`docker/data` auf dem Host, gemountet nach `/data` im Container. Der Container
startet zunächst als root, korrigiert die Besitzrechte von `/data` und wechselt
dann auf einen unprivilegierten Nutzer, bevor der Server startet – damit
funktioniert der Bind-Mount unabhängig davon, wem das Verzeichnis auf dem Host
ursprünglich gehört.

Ist `TEKMERIS_TOKEN` leer, erzeugt der Server beim ersten Start selbst ein
Token und legt es unter `docker/data/access-token` ab; der Pfad steht dann im
Log. Mit gesetztem `TEKMERIS_TOKEN` wird genau dieser Wert verwendet.

Der Healthcheck fragt `GET /api/health` ab; `docker compose ps` zeigt den
Status an.
