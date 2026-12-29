-- Applied at every start, so each statement must be safe to run again.
CREATE TABLE IF NOT EXISTS devices (
    id uuid PRIMARY KEY,
    public_key text NOT NULL UNIQUE,
    platform text NOT NULL,
    app_version text NOT NULL,
    hardware text NOT NULL,
    blocked boolean NOT NULL DEFAULT false,
    joined_at timestamptz NOT NULL DEFAULT now(),
    seen_at timestamptz NOT NULL DEFAULT now()
);
-- Only the hash of an invite is kept: a copy of the database lets nobody join.
CREATE TABLE IF NOT EXISTS invites (
    code_sha256 text PRIMARY KEY,
    expires_at timestamptz NOT NULL,
    device_id uuid REFERENCES devices (id)
);
CREATE TABLE IF NOT EXISTS nonces (
    device_id uuid NOT NULL REFERENCES devices (id),
    nonce text NOT NULL,
    seen_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (device_id, nonce)
);
CREATE INDEX IF NOT EXISTS nonces_seen_at ON nonces (seen_at);
CREATE TABLE IF NOT EXISTS runs (
    id uuid PRIMARY KEY,
    label text NOT NULL,
    model jsonb NOT NULL,
    max_tokens integer NOT NULL,
    rows_total integer NOT NULL,
    status text NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'done', 'failed', 'cancelled')),
    error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz
);
CREATE TABLE IF NOT EXISTS pieces (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL REFERENCES runs (id),
    seq integer NOT NULL,
    prompts jsonb NOT NULL,
    row_count integer NOT NULL,
    copies integer NOT NULL,
    answers jsonb,
    UNIQUE (run_id, seq)
);
CREATE INDEX IF NOT EXISTS pieces_open ON pieces (run_id, seq) WHERE answers IS NULL;
CREATE TABLE IF NOT EXISTS attempts (
    piece_id uuid NOT NULL REFERENCES pieces (id),
    lease integer NOT NULL,
    device_id uuid NOT NULL REFERENCES devices (id),
    state text NOT NULL DEFAULT 'leased' CHECK (state IN ('leased', 'returned', 'accepted', 'rejected', 'released', 'expired')),
    deadline timestamptz NOT NULL,
    -- Exactly what the phone sent and how it signed it, so its signature can still be checked later.
    body text,
    signed_at bigint,
    nonce text,
    signature text,
    reason text,
    milli_paise bigint NOT NULL DEFAULT 0,
    finished_at timestamptz,
    PRIMARY KEY (piece_id, lease)
);
CREATE INDEX IF NOT EXISTS attempts_device ON attempts (device_id, state);
-- One phone never holds, or answers, two copies of the same piece.
CREATE UNIQUE INDEX IF NOT EXISTS attempts_one_copy ON attempts (piece_id, device_id) WHERE state IN ('leased', 'returned', 'accepted');
