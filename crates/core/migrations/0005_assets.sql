-- Documents as project assets: an asset is a named, versioned document
-- (Typst for now, other kinds follow later); each version is an
-- immutable render attempt with its own source/output on disk.

CREATE TABLE assets (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('typst', 'latex', 'pptx', 'docx')),
    title TEXT NOT NULL,
    current_version INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX idx_assets_project_id ON assets(project_id);

CREATE TABLE asset_versions (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    source_path TEXT,
    output_path TEXT,
    preview_count INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (status IN ('rendering', 'ready', 'failed')),
    error TEXT,
    created_by_message_id TEXT,
    note TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (asset_id, version)
);

CREATE INDEX idx_asset_versions_asset_id ON asset_versions(asset_id);
