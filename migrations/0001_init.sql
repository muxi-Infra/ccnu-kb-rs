CREATE TABLE IF NOT EXISTS documents (
    doc_id text PRIMARY KEY,
    doc_type text NOT NULL,
    doc_type_refined text NOT NULL,
    title_raw text NOT NULL,
    title_normalized text NOT NULL,
    summary text NOT NULL,
    body_clean text NOT NULL,
    url text NOT NULL,
    host text NOT NULL,
    source text NOT NULL,
    org_group text,
    authority_tier smallint NOT NULL,
    knowledge_pool text NOT NULL,
    visibility text NOT NULL,
    published_date date,
    audience text[] NOT NULL DEFAULT '{}'::text[],
    topic_tags text[] NOT NULL DEFAULT '{}'::text[],
    key_facts jsonb NOT NULL DEFAULT '[]'::jsonb,
    content_hash text NOT NULL,
    parent_doc_id text,
    series_id text,
    is_latest_in_series boolean NOT NULL DEFAULT true,
    latest_in_series_doc_id text,
    parse_status text,
    extra jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS chunks (
    chunk_id text PRIMARY KEY,
    doc_id text NOT NULL REFERENCES documents(doc_id) ON DELETE CASCADE,
    chunk_index integer NOT NULL,
    chunk_total integer NOT NULL DEFAULT 1,
    section_heading text NOT NULL DEFAULT '',
    text text NOT NULL,
    embed_text text NOT NULL,
    char_start integer,
    char_end integer
);

CREATE TABLE IF NOT EXISTS doc_attachments (
    parent_doc_id text NOT NULL,
    url text NOT NULL,
    attachment_doc_id text,
    name text NOT NULL,
    status text NOT NULL,
    has_text boolean NOT NULL DEFAULT false,
    PRIMARY KEY (parent_doc_id, url)
);

CREATE TABLE IF NOT EXISTS import_runs (
    run_id text PRIMARY KEY,
    generation text NOT NULL,
    source_manifest_sha text,
    documents_count integer,
    chunks_count integer,
    status text NOT NULL,
    detail jsonb NOT NULL DEFAULT '{}'::jsonb,
    started_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz
);

CREATE INDEX IF NOT EXISTS ix_chunks_doc ON chunks (doc_id);
CREATE INDEX IF NOT EXISTS ix_doc_attachments_child ON doc_attachments (attachment_doc_id);
CREATE INDEX IF NOT EXISTS ix_documents_content_hash ON documents (content_hash);
CREATE INDEX IF NOT EXISTS ix_documents_pool_visibility ON documents (knowledge_pool, visibility);
CREATE INDEX IF NOT EXISTS ix_documents_series ON documents (series_id);
