-- Phase 1 schema: settings, providers, models, projects, chats, messages.
-- IDs are UUID strings, timestamps are RFC 3339 UTC text.

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    base_url TEXT NOT NULL,
    api_key TEXT,
    capabilities TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE models (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    context_len INTEGER,
    capabilities TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_models_provider_id ON models(provider_id);

CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT 'general',
    citation_style TEXT,
    main_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    fast_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE chats (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT,
    source_filter TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_chats_project_id ON chats(project_id);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    reasoning TEXT,
    tool_calls TEXT,
    citations TEXT,
    model_id TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_messages_chat_id ON messages(chat_id);
