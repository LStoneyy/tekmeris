
# Tekmeris – Implementierungsplan

> Tekmeris (von τεκμήριον, „sicherer Beweis“) ist ein Agent-Harness für Uni- und Rechtsdokumente. Es arbeitet nur mit lokal betriebenen LLMs und belegt jede Aussage mit einer Quelle.
>
> Diese Datei ist die Arbeitsgrundlage für die Implementierung. Sie ist in Phasen gegliedert, jede mit konkreten Aufgaben und Abnahmekriterien. Den Abschnitt „Grundsätze für die Implementierung“ vor dem Start lesen.

Stand: 2026-12-20

---

## 1. Ziel und Rahmen

- **Ein Nutzer:** Der Eigentümer nutzt die App allein. Es gibt kein Konto-System, nur einen Zugangsschutz für die Server-Instanz.
- **Zwei Auslieferungen, ein Backend:**
  - Server: Docker-Image, deployt per Docker Compose auf Coolify, Web-UI im Browser.
  - Desktop: Tauri-2-App (.app für macOS). Sie bettet denselben Rust-Kern im eigenen Prozess ein.
- **Nur lokale LLMs:** Anbindung an Ollama, LM Studio und beliebige OpenAI-kompatible Endpunkte. Die Modelle laufen auf einem separaten PC und werden per API angesprochen (typisch: Qwen-Modelle mit 27B bis 35B Parametern). Die App lädt selbst keine Modelle herunter.
- **„Lokal“ betrifft KI und OCR:** Websuche, Web-Fetch und Literatur-APIs (OpenAlex, Crossref, Semantic Scholar, Unpaywall, Open Legal Data) sind ausdrücklich erlaubt.
- **Alle eingesetzten Werkzeuge sind Open Source.**
- **Kernprinzip Belegpflicht:** Jede inhaltliche Aussage des Agents verweist auf eine Quelle (Chunk, Seite, URL, Norm). Aussagen ohne Beleg werden markiert.

## 2. Anwendungsfälle

1. **Literaturrecherche (Uni):** Zu einem Thema Literatur finden, PDFs laden und Fragen mit wörtlichen Zitaten, Seitenzahl und Literaturverzeichnis beantworten. Zotero ist dabei die führende Literaturquelle.
2. **Lernen:** Nach dem Vorbild von Open Notebook Zusammenfassungen, Notizen, Quizfragen und Karteikarten mit FSRS-Wiederholung erstellen, alles mit Verweis auf die Quelle.
3. **Dokumente erstellen:** Hausarbeiten und Handouts in LaTeX (Hauptformat), Typst oder Word erstellen, dazu Folien als Beamer, Typst/Touying oder .pptx. Jedes Ergebnis wird als Projekt-Asset gespeichert und im Chat als Vorschau angezeigt.
4. **Rechnungspositionen recherchieren:** Für eine geplante Rechnung prüfen, welche Positionen und Pflichtangaben rechtlich korrekt sind, z. B. § 14 UStG, Kleinunternehmerregelung oder Reverse Charge. Jede Position wird mit Norm oder Quelle belegt. PDF-Rechnung und ZUGFeRD/XRechnung kommen erst später.
5. **Rechtsfragen (nur für den Eigentümer selbst):** Recherche in Gesetzen, Urteilen und im Web. Die Antwort belegt jede Aussage mit Paragraph, Aktenzeichen oder URL und zeigt den Hinweis „keine Rechtsberatung“.

## 3. Architektur

```
┌────────────────────┐   ┌──────────────────────────┐
│ Web-UI im Browser  │   │ Tauri .app (macOS)       │
│ (Docker/Coolify)   │   │ Kern im selben Prozess   │
└─────────┬──────────┘   └────────────┬─────────────┘
          │  HTTP + SSE               │  HTTP + SSE (127.0.0.1:<zufall>, Session-Token)
          ▼                           ▼
┌──────────────────────────────────────────────────────┐      ┌──────────────────────────┐
│ tekmeris-core (Rust)                                 │─────▶│ LLM-Endpunkte (Modell-PC)│
│  ├─ API: Axum, REST + SSE, Frontend via rust-embed   │      │ Ollama / LM Studio /     │
│  ├─ Agent-Harness: Modi, Rezepte, JSON-Schema,       │      │ OpenAI-kompatibel        │
│  │   Prüfschritt für Belege                          │      └──────────────────────────┘
│  ├─ Retrieval: SQLite FTS5 + sqlite-vec,             │      ┌──────────────────────────┐
│  │   Embeddings über externen Dienst                 │─────▶│ MCP-Werkzeuge            │
│  ├─ Werkzeuge im Kern: Typst, Tectonic, Hayagriva,   │      │ Docling (PDF/OCR)        │
│  │   Web-Fetch, Literatur-APIs, Zotero, Such-Adapter │      │ OfficeCLI (.docx/.pptx)  │
│  └─ MCP-Client (rmcp)                                │      │ später: E-Rechnung       │
└───────────────┬──────────────────────────────────────┘      └──────────────────────────┘
                ▼
   Daten: /data/db/tekmeris.sqlite, /data/files/…
```

### 3.1 Betriebsarten (Auswahl bei der Ersteinrichtung)

| Betriebsart | Kern und Daten | Websuche | OCR | Zotero |
| --- | --- | --- | --- | --- |
| Standalone (.app allein) | Im Prozess der .app, Daten im App-Datenordner | Such-Adapter: SearXNG-URL (z. B. auf dem Modell-PC) oder Brave Search API | Docling als Container auf dem Modell-PC (URL) oder als Sidecar | Lokale Zotero-API + Better BibTeX JSON-RPC |
| Server (Docker auf Coolify) | Im Container, Daten auf Bind Mounts | SearXNG im Compose-Stack oder Brave | Docling-Container im Stack | Zotero-Web-API mit API-Schlüssel (Bibliothek ist mit zotero.org synchronisiert) |
| .app als Client | Auf dem Server; die .app ist nur Oberfläche | wie Server | wie Server | wie Server |

- Die Oberfläche ist in allen drei Betriebsarten identisch. Es ändern sich nur die API-Basis-URL und der Datenort.
- Ein Abgleich zwischen lokalen und Server-Daten ist für Version 1 nicht vorgesehen. Projekte lassen sich als Datei (ZIP mit JSON und Dateien) exportieren und importieren.

## 4. Tech-Stack

| Schicht | Wahl | Hinweise |
| --- | --- | --- |
| Sprache Backend | Rust (stable), Tokio | Cargo-Workspace |
| HTTP | Axum | REST + Server-Sent Events für Chat-Streaming |
| Desktop | Tauri 2 | Startet den Axum-Router auf 127.0.0.1 mit Zufallsport; das Frontend erhält Port und Token über ein Tauri-Command |
| Frontend | SvelteKit (adapter-static), TypeScript, Tailwind, shadcn-svelte | Der Build wird per `rust-embed` in die Binärdatei eingebettet |
| Datenbank | SQLite über `sqlx` (WAL), FTS5 | Migrationen mit `sqlx migrate` |
| Vektorsuche | `sqlite-vec` | Hybrid-Suche: FTS5 (BM25) + Vektor, Fusion per RRF, danach Reranker |
| Embeddings | Externer OpenAI-kompatibler Dienst (`/v1/embeddings`) | Mehrsprachiges Modell, empfohlen bge-m3; ohne Dienst reine Volltextsuche. `fastembed` (ONNX) mit Reranker nur noch als Bauoption `local-embeddings` |
| LLM-Client | Eigener dünner OpenAI-kompatibler Client (reqwest), optional `rig` | Muss Tool-Calling, `response_format`/JSON-Schema und Streaming können; Ollama zusätzlich über die native API (`format`, `num_ctx`) |
| Tool-Protokoll | MCP über `rmcp` | Für externe Werkzeuge (Docling, OfficeCLI, später E-Rechnung) |
| Satz | Tectonic (LaTeX, Hauptformat), Typst über `typst-as-lib` | Typst liefert schnelle SVG/PDF-Vorschau; Tectonic erzeugt PDF; biber für biblatex mitliefern |
| Zitate | Hayagriva (CSL) | Für Typst und formatierte Literaturlisten; für LaTeX übernimmt biblatex den Stil |
| Folien | LaTeX Beamer, Typst + Touying, .pptx über OfficeCLI | Gemeinsames Zwischenformat „Foliengliederung“ (siehe 6.4) |
| PDF/OCR | Docling (docling-serve) über HTTP/MCP | Fallback ohne Docling: einfache Textextraktion in Rust (z. B. `pdf-extract`/`lopdf`) |
| Websuche | Such-Adapter mit Backends SearXNG (JSON-API) und Brave Search API | Trait `SearchProvider` |
| Web-Fetch | reqwest + Readability-Extraktion + HTML→Markdown | Speichert URL, Titel und Abrufzeitpunkt als Quelle |
| Recht | Open Legal Data (REST-API oder MCP), Bundesgesetze als XML von gesetze-im-internet.de, lokal gespiegelt | Normen werden mit Paragraph und Absatz zitiert |
| Deployment | Docker Compose (Coolify), Basis `debian:bookworm-slim` | Bind Mounts unter `./data` |

## 5. Repository-Struktur

```
tekmeris/
├─ PLAN.md
├─ README.md
├─ Cargo.toml                    # Workspace
├─ crates/
│  ├─ core/                      # Domäne, Harness, Retrieval, Werkzeuge, Axum-Router (lib)
│  │  ├─ src/api/                # Routen, SSE, Auth-Middleware
│  │  ├─ src/llm/                # Provider-Client, Fähigkeitstest, Tool-Call-Fallback
│  │  ├─ src/harness/            # Modi, Rezepte, Agent-Loop, Prüfschritt
│  │  ├─ src/retrieval/          # Chunking, Embeddings, Hybrid-Suche, Reranker
│  │  ├─ src/sources/            # Upload, PDF, Web-Fetch, Zotero, Literatur-APIs, Recht
│  │  ├─ src/tools/              # Tool-Registry (eingebaut + MCP)
│  │  ├─ src/docs/               # Typst, Tectonic, Hayagriva, Folien, Assets
│  │  ├─ src/learn/              # Karteikarten, Quiz, FSRS
│  │  └─ migrations/
│  ├─ server/                    # bin: liest Config/ENV, startet core::router
│  └─ mcp-clients/               # optionale Wrapper/Adapter für externe MCP-Werkzeuge
├─ app/                          # Tauri 2 (src-tauri), nutzt crates/core
├─ web/                          # SvelteKit-Frontend
├─ docker/
│  ├─ Dockerfile                 # Multi-Stage: web build → cargo build → slim runtime
│  └─ compose.yaml               # tekmeris, searxng, docling, (officecli)
└─ docs/                         # Architektur-Notizen, ADRs
```

## 6. Fachliches Design

### 6.1 Datenmodell (SQLite, erste Fassung)

- `settings` (Schlüssel/Wert, inkl. Betriebsart, Such-Backend, Docling-URL)
- `providers` (id, name, kind: ollama|lmstudio|openai_compat, base_url, api_key?, capabilities JSON)
- `models` (id, provider_id, name, role: main|fast, context_len, capabilities JSON)
- `projects` (id, name, mode, citation_style, main_model_id, fast_model_id, created_at)
- `chats` (id, project_id, title, source_filter JSON, created_at)
- `messages` (id, chat_id, role, content, tool_calls JSON, citations JSON, created_at)
- `sources` (id, project_id, kind: pdf|web|zotero|law|decision|note, title, authors, year, doi, url, zotero_key, citekey, file_path, fetched_at, meta JSON)
- `chunks` (id, source_id, ordinal, text, page_from, page_to, section, token_count) + FTS5-Tabelle + `vec0`-Tabelle
- `assets` (id, project_id, kind: latex|typst|docx|pptx|pdf|svg, path, version, created_by_message_id)
- `notes` (id, project_id, body, source_refs JSON)
- `cards` (id, project_id, front, back, source_refs JSON, fsrs_state JSON, due_at)
- `tool_runs` (id, message_id, tool, input JSON, output JSON, duration_ms, status)

Dateien liegen unter `/data/files/<project_id>/{sources,assets,exports}/`.

### 6.2 Agent-Harness

1. **Modi** (`research`, `learn`, `write`, `invoice`, `legal`, `general`): Jeder Modus definiert einen kurzen Systemprompt, eine Liste erlaubter Tools (in der Regel 3 bis 8) und Standard-Rezepte.
2. **Rezepte:** Feste Abläufe als Zustandsmaschine in Rust, z. B. `literature_review`, `flashcards_from_sources`, `slides_from_outline` und `invoice_items_research`. Das Modell trifft pro Schritt nur eine kleine, schemagebundene Entscheidung.
3. **Freier Agent-Loop** für offene Fragen. Er läuft mit maximal N Schritten (Standard 8) und bekommt nur die Tools des Modus.
4. **Strukturierte Ausgaben:** JSON-Schema für Tool-Argumente und Zwischenergebnisse. Ungültige Ausgaben werden mit der Fehlermeldung zurückgegeben, höchstens 2 Wiederholungen.
5. **Tool-Call-Fallback:** Kann ein Modell kein natives Tool-Calling, schreibt es den Aufruf als JSON-Block in den Text. Der Harness parst diesen Block.
6. **Belege per ID:** Abgerufene Chunks gehen mit stabilen Labels (`[S1]`, `[S2]`, …) in den Kontext. Das Modell darf nur diese Labels zitieren. Die API liefert `citations` mit Abbildung Label → chunk_id, source_id und Seite.
7. **Prüfschritt:** Nach der Antwort prüft das schnelle Modell oder der Reranker jeden Satz mit Zitat: Stützt der Chunk die Aussage? Ergebnis je Satz: `supported`, `weak` oder `unsupported`. Die UI markiert schwache und ungedeckte Sätze.
8. **Kontextbudget:** Retrieval liefert 5 bis 8 Chunks nach dem Reranking. Ältere Chatverläufe werden zusammengefasst und Tool-Ergebnisse gekürzt. Das Budget richtet sich nach der Kontextlänge des Modells.
9. **Zwei Modellrollen:** `main` für Antworten, `fast` für Routing, Zusammenfassung und Prüfung. Beide sind je Projekt einstellbar.
10. **Fähigkeitstest beim Anlegen eines Modells:** Tool-Calling, JSON-Schema, Streaming, Kontextlänge und eine kurze Deutsch-Probe. Das Ergebnis wird in `models.capabilities` gespeichert und steuert den Harness.

### 6.3 Werkzeuge (Tool-Registry)

| Tool | Modus | Ort |
| --- | --- | --- |
| `search_sources` (Hybrid-Suche im Projekt) | alle | Kern |
| `web_search` | research, legal, invoice, general | Kern (Such-Adapter) |
| `web_fetch` | research, legal, invoice, general | Kern |
| `literature_search` (OpenAlex, Crossref, Semantic Scholar) | research | Kern |
| `fetch_open_access_pdf` (Unpaywall) | research | Kern |
| `zotero_search`, `zotero_get_item`, `zotero_get_pdf`, `zotero_bibliography` | research, write, learn | Kern |
| `ingest_document` (PDF → Markdown/Chunks) | alle | Docling über MCP/HTTP, Fallback im Kern |
| `law_lookup` (Norm nach Gesetz/§), `case_search` | legal, invoice | Kern (lokale Gesetze) + Open Legal Data |
| `create_note`, `create_flashcards`, `create_quiz` | learn | Kern |
| `render_typst`, `render_latex` | write | Kern |
| `create_slides` (aus Foliengliederung) | write | Kern (Beamer/Touying) bzw. OfficeCLI (.pptx) |
| `office_edit` (.docx/.pptx/.xlsx) | write | OfficeCLI über MCP |

### 6.4 Dokumente und Folien

- Jedes Dokument ist ein **Asset** mit Versionen. Die Vorschau zeigt Typst als SVG, LaTeX und Office-Dateien als PDF bzw. PNG (OfficeCLI `view screenshot`).
- **Foliengliederung** als Zwischenformat (JSON): `[{title, key_message, bullets[], source_refs[], notes}]`. Daraus entstehen Beamer, Touying oder .pptx.
- **Literaturverzeichnis:** Für LaTeX exportiert Better BibTeX bzw. die Zotero-API eine `.bib`-Datei, der Stil kommt aus biblatex. Für Typst und Word wird der CSL-Stil aus Zotero über Hayagriva angewendet.

### 6.5 Zotero

- In der .app wird die lokale API unter `http://localhost:23119/api/` gelesen. Dafür muss in Zotero „Allow other applications on this computer to communicate with Zotero“ aktiviert sein. Zusätzlich liefert Better BibTeX per JSON-RPC (`/better-bibtex/json-rpc`) Citekeys, Suche, Export und Literaturverzeichnis.
- Auf dem Server wird die Zotero-Web-API (`api.zotero.org`) mit API-Schlüssel und User-ID aus den Einstellungen genutzt.
- Beide Wege implementieren einen gemeinsamen Trait `ZoteroClient`.

### 6.6 Design

- Palette: `#4E0110` (Bordeaux), `#881600` (Rotbraun), `#C16200` (Orange), `#E3E36A` (Gelb), `#CBFF8C` (Lindgrün). Neutraltöne sind `#FAF7F2` (hell) und `#1A0A0C` (dunkel).
- Rollen:
  - Bordeaux: Text und Primärfarbe.
  - Rotbraun: Links und Zitatmarker.
  - Orange: nur Warnungen und Icons. Auf hellem Grund ist der Kontrast 3,9:1, also nicht für Fließtext verwenden.
  - Gelb: Textmarker für belegte Stellen.
  - Lindgrün: Akzent für aktiven Modus und „geprüft“, nur auf dunklem Grund.
- Hell- und Dunkelmodus, schlicht, keine Verläufe, keine Schatten.
- Layout:
  - Links: Projekte und Chats.
  - Mitte: Chat mit aufklappbaren Tool-Karten.
  - Rechts: einklappbares Panel für Quellen, Vorschau und Notizen.
  - Ein Klick auf einen Zitatmarker öffnet die Fundstelle mit gelb markierter Passage.
- Responsive bis Tablet-Breite.

## 7. Phasen

Jede Phase endet mit einem prüfbaren Ergebnis. Die Phasen in Reihenfolge abarbeiten. Innerhalb einer Phase sind die Aufgaben Vorschläge, das Abnahmekriterium ist verbindlich.

### Phase 1 – Fundament

- [x] Cargo-Workspace mit `crates/core` und `crates/server`, dazu `app/` (Tauri 2) und `web/` (SvelteKit, adapter-static)
- [x] Konfiguration über ENV und Datei: `TEKMERIS_DATA_DIR`, `TEKMERIS_BIND`, `TEKMERIS_TOKEN`
- [x] SQLite mit sqlx-Migrationen für settings, providers, models, projects, chats und messages
- [x] Provider-Verwaltung (Ollama, LM Studio, OpenAI-kompatibel), Modellliste abrufen, Fähigkeitstest
- [x] Chat mit Streaming per SSE, Projekte und Chats anlegen, umbenennen und löschen
- [x] Auth-Middleware: Bearer-Token bzw. Session-Cookie. In Tauri wird ein Zufallstoken pro Start erzeugt.
- [x] Frontend: Layout mit drei Spalten, Palette als Design-Tokens, Hell- und Dunkelmodus
- [x] Tauri: Kern auf 127.0.0.1 mit Zufallsport starten, Port und Token per Command ans Frontend geben, Ersteinrichtung mit Wahl der Betriebsart
- [x] Dockerfile (Multi-Stage) und `compose.yaml` mit Bind Mount `./data:/data`, Healthcheck
- [x] CI: `cargo fmt`, `clippy`, `cargo test`, Frontend-Build

**Fertig, wenn:** Ein Chat mit Streaming läuft sowohl per `docker compose up` im Browser als auch in der .app gegen einen Ollama- oder LM-Studio-Endpunkt auf einem anderen Rechner. Die Daten liegen nachweislich im Bind Mount.

### Phase 2 – Quellen und Belege

- [x] Upload (PDF, DOCX, Markdown, TXT) und Ingest über Docling (URL konfigurierbar), Fallback auf einfache Textextraktion
- [x] Chunking mit Seitenbezug, Embeddings (externer Dienst, fastembed als Bauoption), FTS5 + sqlite-vec, Hybrid-Suche mit RRF, Reranker
- [x] Such-Adapter (`SearchProvider`) mit SearXNG und Brave, `web_fetch` mit Readability, Webseiten als Quelle speichern
- [x] Harness: Modi, Tool-Registry, Agent-Loop, JSON-Schema-Erzwingung, Tool-Call-Fallback
- [x] Belege per ID, `citations` in der API, Zitatmarker in der UI, Quellpanel mit markierter Passage
- [x] Prüfschritt mit Satz-Markierung
- [x] Docling- und SearXNG-Dienste in `compose.yaml`
- [x] Testsatz: 10 Fragen zu 3 Beispiel-PDFs mit erwarteten Fundstellen als automatischer Eval (`cargo test --features eval` oder eigenes CLI)

**Fertig, wenn:** Ein Qwen-Modell mit rund 27B beantwortet mindestens 8 von 10 Testfragen mit korrekter Fundstelle (Quelle und Seite), und ungedeckte Sätze werden markiert.

### Phase 3 – Literatur und Lernen

- [x] `ZoteroClient` (lokale API + Better BibTeX; Web-API), Bibliothek durchsuchen, Einträge und PDFs als Quellen übernehmen
- [x] `literature_search` über OpenAlex, Crossref und Semantic Scholar, Open-Access-PDFs über Unpaywall, Duplikaterkennung über DOI
- [x] Rezept `literature_review`: Suchanfragen erzeugen → Treffer → Auswahl → Ingest → Antwort mit wörtlichen Zitaten und Seitenzahl → Literaturverzeichnis im Projektstil
- [x] Hayagriva für formatierte Verzeichnisse, `.bib`-Export
- [x] Lernfunktionen: Zusammenfassung je Quelle oder Kapitel, Notizen, Quiz, Karteikarten mit FSRS-Planung, alle mit `source_refs`

**Fertig, wenn:** Eine Recherche zu einem Beispielthema liefert mindestens 5 relevante Quellen (aus Zotero oder OpenAlex) und eine Antwort mit wörtlichen Zitaten, Seitenzahlen und einem korrekt formatierten Literaturverzeichnis.

### Phase 4 – Dokumente und Folien

- [x] Assets mit Versionen, Vorschau-Panel
- [x] LaTeX über Tectonic inkl. biber, Typst über typst-as-lib (SVG-Vorschau, PDF-Export) (Bibliographie über biblatex mit bibtex statt biber, siehe `docs/adr/0010-latex-tectonic.md`)
- [x] Rezept `slides_from_outline`: Foliengliederung → Beamer, Touying oder .pptx (Beamer und .pptx; Touying entfällt, siehe `docs/adr/0009-typst-bibliothek.md`)
- [x] OfficeCLI als MCP-Werkzeug (Sidecar in der .app, Container auf dem Server) für .docx und .pptx, Vorschau über `view screenshot` (direkter Programmaufruf statt MCP, Vorschau als SVG, nur .pptx; siehe `docs/adr/0011-officecli-direkt.md`)
- [x] Bearbeitung per Chat („Folie 3 kürzer“) und direkt im Editor (Quelltext-Editor für LaTeX und Typst)

**Fertig, wenn:** Aus einem Projekt mit Quellen entstehen ein Hausarbeit-Gerüst als LaTeX-PDF mit Literaturverzeichnis und ein Foliensatz als .pptx. Beide werden im Chat als Vorschau angezeigt.

### Phase 5 – Rechnungspositionen und Recht

- [x] Bundesgesetze als XML von gesetze-im-internet.de laden, parsen, als Quellen mit Paragraph und Absatz indizieren und regelmäßig aktualisieren
- [x] Open Legal Data anbinden (REST-API oder MCP) für Urteile und Normen
- [x] Rezept `invoice_items_research`: Rahmendaten (Leistung, Kunde im In- oder Ausland, Steuerstatus) → Recherche in Normen und Web → Liste zulässiger Positionen und Pflichtangaben, jede mit Norm oder Quelle
- [x] Modus `legal`: Antworten mit Paragraph, Aktenzeichen oder URL und dauerhaftem Hinweis „keine Rechtsberatung“

**Fertig, wenn:** Für drei Beispielfälle (Kleinunternehmer, Regelbesteuerung, Leistung an Unternehmen im EU-Ausland) liefert Tekmeris die Positionen und Pflichtangaben mit korrekten Normverweisen.

### Später (nicht Teil von Version 1)

- PDF-Rechnungen aus Typst-Vorlage, ZUGFeRD/XRechnung (z. B. über `mcp-einvoicing-de` oder `drafthorse` als MCP-Container, lokale Validierung)
- Abgleich zwischen .app und Server
- paper-qa als optionaler „Tiefenmodus“-Container
- Audio-Zusammenfassungen (Podcast-Funktion wie bei Open Notebook)

## 8. Grundsätze für die Implementierung

- Der Kern (`crates/core`) kennt weder Tauri noch Docker. Er bekommt Datenpfad, Bind-Adresse und Token per Config.
- Jedes externe Werkzeug steht hinter einem Trait (`LlmProvider`, `SearchProvider`, `ZoteroClient`, `DocumentIngestor`, `Renderer`), damit Fallbacks und Tests möglich sind.
- Keine Cloud-LLMs, keine Telemetrie.
- Die Zotero-Local-API niemals nach außen weiterreichen. Sie ist unauthentifiziert.
- Netzwerkzugriffe von Tools mit Timeout, Größenlimit und User-Agent ohne persönliche Daten.
- Tests: Unit-Tests je Modul, Integrationstests für die API, ein Eval-Set für Belege (Phase 2). LLM-Aufrufe in Tests über einen Mock-Provider.
- Kleine, überprüfbare Commits pro Aufgabe. Die Checkbox in dieser Datei abhaken, wenn eine Aufgabe erledigt ist.
- Bei Unklarheiten die Entscheidung in `docs/adr/NNNN-titel.md` festhalten und mit der einfachsten tragfähigen Lösung weitermachen.

## 9. Quellen

- paper-qa: https://github.com/Future-House/paper-qa
- OfficeCLI: https://github.com/iOfficeAI/OfficeCLI
- Open Notebook: https://github.com/lfnovo/open-notebook
- rig: https://docs.rs/crate/rig/0.43.0
- tauri-plugin-axum (Alternative ohne Port, Streaming laut Doku eingeschränkt): https://docs.rs/crate/tauri-plugin-axum/0.9.0
- typst-as-lib: https://docs.rs/crate/typst-as-lib/0.15.5
- Hayagriva: https://docs.rs/crate/hayagriva/latest
- Touying: https://touying-typ.github.io/docs/intro
- fastembed-rs: https://docs.rs/crate/fastembed/5.17.1
- sqlite-vec: https://github.com/asg017/sqlite-vec
- docling-serve: https://pypi.org/project/docling-serve/
- Zotero Local API: https://www.zotero.org/support/dev/web_api/v3/local_api
- Better BibTeX JSON-RPC: https://retorque.re/zotero-better-bibtex/exporting/json-rpc/
- Open Legal Data: https://openlegaldata.io/open-data
- mcp-einvoicing-de: https://pypi.org/project/mcp-einvoicing-de/
- python-drafthorse: https://github.com/pretix/python-drafthorse
