# Tekmeris

Tekmeris (from τεκμήριον, "sure proof") is an agent harness for university and legal documents. It works only with language models you run yourself and backs every statement with a source: a passage from one of your documents, a paragraph of a law, or a court decision.

![A chat answer with source markers and the cited passage opened next to it](docs/screenshots/chat-citations.png)

The interface is in German. The models do not run inside Tekmeris; they run on a machine of your choice and are reached over Ollama, LM Studio or any OpenAI-compatible endpoint. Nothing is sent to a cloud service and there is no telemetry.

## What it does

- **Sources and citations.** Upload PDFs, Word files (`.docx`), Markdown or text, or add a web page. Answers cite the passage they rely on; each sentence is checked against its source and marked when the evidence is weak or missing.
- **Literature.** Search OpenAlex, Crossref and Semantic Scholar, import from a local Zotero, and export a bibliography (several citation styles, BibTeX).
- **Learning.** Summaries, notes, quizzes and flashcards generated from a source, with spaced repetition (FSRS).
- **Documents and slides.** A term-paper scaffold as LaTeX PDF with bibliography, slide decks as Beamer or `.pptx`, Typst documents. Documents are versioned, previewed in the chat and can be edited by chat ("shorten slide 3") or in a source editor.
- **Law and invoices.** German federal laws from gesetze-im-internet.de, indexed by paragraph and subsection, and court decisions from Open Legal Data. A recipe derives the permissible items and mandatory details of an invoice from the relevant norms. Tekmeris does not give legal or tax advice and says so in every answer.

| | |
|---|---|
| ![A slide deck created from the project sources, shown as a card in the chat](docs/screenshots/slides-chat.png) | ![The document viewer with a slide preview and version selector](docs/screenshots/slides-viewer.png) |
| ![Flashcards generated from a source](docs/screenshots/learning-cards.png) | ![Mandatory invoice details with references to the norms](docs/screenshots/invoice-result.png) |

## Requirements

- A machine that serves a chat model through Ollama, LM Studio or an OpenAI-compatible API. The model should support tool calling; structured output (JSON schema) makes the recipes more reliable. The setup wizard probes both.
- Optional: an embedding model on an OpenAI-compatible endpoint (tested with `bge-m3`) for semantic search. Without one, search runs on full text only.
- Docker for the server, or macOS (Apple Silicon or Intel) for the desktop app.

## Run with Docker

The server is a single container with the frontend built in.

```sh
git clone https://github.com/LStoneyy/tekmeris.git
cd tekmeris/docker
docker compose up -d --build
```

Then open `http://localhost:8080`.

1. **Sign in.** If `TEKMERIS_TOKEN` is not set, the server creates an access token on first start and stores it in `docker/data/access-token`; the log names the path. Paste it into the login form.
2. **Connect your models.** The setup wizard asks for the address of your model server, lists its models, lets you pick a main model and tests its capabilities.
3. **Optional: semantic search.** Under *Einstellungen → Suche in Quellen* set *Semantische Suche* to *Externer Dienst* and enter the embedding model's name (and address, if it differs from the chat model's).

Two variables can be set in the environment or in a `.env` file next to `compose.yaml`:

| Variable | Meaning | Default |
|---|---|---|
| `TEKMERIS_TOKEN` | Access token. Empty: generated on first start. | empty |
| `TEKMERIS_PORT` | Port on the host. | `8080` |

All data (SQLite database, uploaded files, rendered documents, caches) lives in `docker/data` on the host, mounted at `/data`. Back up that folder to back up everything. The container starts as root only to fix the ownership of `/data` and then runs the server as an unprivileged user.

The image already contains Tectonic (LaTeX) and OfficeCLI (`.pptx`). The first LaTeX compile downloads the packages it needs into the data folder, so it takes longer and needs internet access once.

The model server must be reachable from inside the container. A model server on the Docker host itself is reached at `http://host.docker.internal:<port>` on macOS and Windows.

### Optional services

Two more services start only with a profile:

```sh
docker compose --profile search up -d --build    # SearXNG for web search
docker compose --profile docling up -d --build   # Docling for document conversion
```

Both are reachable only inside the Compose network. Enter `http://searxng:8080` and `http://docling:5001` in the app settings. SearXNG needs `SEARXNG_SECRET` to be set, for example with `openssl rand -hex 32`; its configuration is in `docker/searxng/settings.yml`.

### Exposing the server

Tekmeris is built for a home network or a private overlay network. The session cookie is not marked `Secure`, so the server also works over plain HTTP there. If you make it reachable from outside, put it behind a reverse proxy with TLS and set a strong `TEKMERIS_TOKEN`.

## macOS app

The desktop app (Tauri 2) starts the same server inside the app and stores its data in the user's application data folder.

```sh
scripts/fetch-tools.sh        # once: downloads Tectonic and OfficeCLI, verified by checksum
cd app
pnpm install
pnpm build                    # builds target/release/bundle/macos/Tekmeris.app
```

This needs Rust (stable), Node 24 and pnpm. The app is not signed or notarized; on another Mac it has to be opened once through the context menu.

## Configuration of the server binary

Outside Docker the server reads these environment variables. A `config.toml` in the data folder (or at `TEKMERIS_CONFIG`) may set `data_dir`, `bind` and `token`; the environment takes precedence.

| Variable | Meaning | Default |
|---|---|---|
| `TEKMERIS_DATA_DIR` | Folder for database, files and caches. | `./data` |
| `TEKMERIS_BIND` | Address and port to listen on. | `127.0.0.1:8080` |
| `TEKMERIS_TOKEN` | Access token. | generated |
| `TEKMERIS_CORS_ORIGINS` | Comma-separated origins allowed to call the API. | none |
| `TEKMERIS_TECTONIC` | Path to the `tectonic` program. | looked up in `PATH` |
| `TEKMERIS_OFFICECLI` | Path to the `officecli` program. | looked up in `PATH` |

Without Tectonic or OfficeCLI the app still runs; the LaTeX and `.pptx` functions are shown as unavailable.

## Development

```
crates/core     Rust core: API (Axum), agent harness, retrieval, tools, recipes
crates/server   server binary
crates/eval     citation benchmark
app/            Tauri 2 app for macOS
web/            SvelteKit frontend (Svelte 5, TypeScript, Tailwind)
docker/         Dockerfile and Compose file
docs/adr/       decisions that deviate from the plan
```

Run the server and the frontend side by side; the dev server proxies `/api` to port 8080.

```sh
cargo run -p tekmeris-server          # API on 127.0.0.1:8080
cd web && pnpm install && pnpm dev    # frontend on localhost:5173
```

To serve the frontend from the binary instead, build it first:

```sh
cd web && pnpm build && cd ..
cargo run -p tekmeris-server --features embedded-frontend
```

Checks:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

cd web
pnpm lint && pnpm check && pnpm test
pnpm e2e:install    # once: Chromium for Playwright
pnpm e2e            # browser tests against a built-in stand-in for the model server
```

The browser tests need the binary with the embedded frontend (see above). They can also run against a real model server:

```sh
TEKMERIS_E2E_LLM_URL=http://<model-host>:<port>/v1 TEKMERIS_E2E_LLM_MODEL=<model-name> pnpm e2e
```

### Citation benchmark

`crates/eval` measures how reliably an answer cites the right passage. Ten questions about three sample PDFs, each with an expected source and page, run through the real chat path.

```sh
cargo run -p tekmeris-eval -- generate
cargo run -p tekmeris-eval -- run --base-url http://<model-host>:<port>/v1 --model <model-name>
```

`generate` renders the texts in `eval/corpus/` to `eval/pdfs/`. `run` sets up a fresh data folder, uploads the PDFs and asks the questions one by one. With `--embedding-model <name>` (and `--embedding-url` if needed) the run uses semantic search; otherwise full text only. The exit code is 0 when at least `--min-pass` (default 8) questions pass; `--json <path>` writes the full report.

## Limitations

- The interface and the prompts are German.
- Laws cover German federal law only; state law and EU law are not included.
- `.docx` output is not implemented; slides come as Beamer or `.pptx`.
- The Zotero import has only been tested against a stand-in, not against a real Zotero.
- Quality depends on the model. Small models cite less reliably and are slower on long structured answers.

The roadmap is in [PLAN.md](PLAN.md); the reasons for deviations from it are in [docs/adr](docs/adr/README.md).
