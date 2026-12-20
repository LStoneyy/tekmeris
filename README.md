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
