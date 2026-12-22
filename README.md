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

Für LaTeX- und Office-Dokumente sind Tectonic und OfficeCLI bereits im Image
enthalten. Für die Mac-App müssen beide einmalig per `scripts/fetch-tools.sh`
heruntergeladen werden, bevor `tauri build` läuft; das Skript legt sie unter
`app/src-tauri/binaries/` ab, wie es Tauris `externalBin` erwartet.

Zwei weitere Dienste sind optional und starten nur über ein Profil: `docker
compose --profile search up -d --build` für die lokale Suche (SearXNG,
Konfiguration unter `docker/searxng/settings.yml`) und `docker compose
--profile docling up -d --build` für die Dokumentenkonvertierung (Docling).
Beide sind nur im Compose-Netz erreichbar; in den Einstellungen der App werden
`http://searxng:8080` und `http://docling:5001` eingetragen. Für SearXNG muss
`SEARXNG_SECRET` gesetzt sein, zum Beispiel mit `openssl rand -hex 32`.

## Eval

`crates/eval` misst, wie zuverlässig eine Antwort tatsächlich die richtige
Fundstelle zitiert: Zehn Fragen zu drei Beispiel-PDFs (je mit erwarteter
Quelle und Seite) laufen durch den echten Chat-Pfad, nicht durch eine
Attrappe. Für jede Frage zählt `citation_ok`, ob mindestens ein verwendetes
Zitat auf die richtige Quelle und Seite zeigt, und `answer_ok`, ob der
Antworttext die erwarteten Angaben enthält; beides zusammen ergibt `pass`.

Start:

```sh
cargo run -p tekmeris-eval -- generate
cargo run -p tekmeris-eval -- run --base-url http://100.87.111.55:8012/v1 --model qwen3-4b-a35b
```

`generate` rendert die Texte aus `eval/corpus/` nach `eval/pdfs/`. `run`
baut einen frischen Datenordner auf (per `--data-dir` auch dauerhaft),
legt Provider, Modell und Projekt an, lädt die drei PDFs hoch und schickt
die zehn Fragen einzeln durch einen eigenen Chat. Mit `--embedding-model
<name>` (z. B. `--embedding-model bge-m3`) nutzt der Lauf den externen
Einbettungsdienst: `run` setzt das Modell (und mit `--embedding-url` die
Basis-URL) vor dem Hochladen und wartet danach, bis der Dienst antwortet und
alle Chunks indexiert sind. Ohne `--embedding-model` läuft die Suche nur per
Volltextsuche, ohne Wartezeit. Am Ende steht eine Tabelle sowie „N von 10 bestanden“;
der Exit-Code ist 0, wenn mindestens `--min-pass` (Standard 8) Fragen
bestanden haben, sonst 1. Mit `--json <Pfad>` schreibt `run` den vollen
Bericht zusätzlich als Datei.
