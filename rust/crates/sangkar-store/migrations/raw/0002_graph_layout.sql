ALTER TABLE edge ADD COLUMN occurrences INTEGER NOT NULL DEFAULT 1 CHECK (occurrences > 0);

CREATE TABLE node_layouts (
    id INTEGER PRIMARY KEY REFERENCES node(id) ON DELETE CASCADE,
    x REAL NOT NULL,
    y REAL NOT NULL,
    degree INTEGER NOT NULL
);
CREATE VIRTUAL TABLE node_spatial_idx USING rtree(id, min_x, max_x, min_y, max_y);

-- The original edge table remains the source of call-site evidence for trace and impact.
CREATE TABLE graph_call_edges (
    source INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
    target INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
    weight INTEGER NOT NULL CHECK (weight > 0),
    PRIMARY KEY (source, target)
) WITHOUT ROWID;
CREATE INDEX idx_graph_call_edges_target ON graph_call_edges(target, source);

-- A no-change run against an older published graph still needs to generate coordinates.
INSERT INTO meta(key, value)
SELECT 'rebuild_required', '1' WHERE EXISTS (SELECT 1 FROM meta WHERE key = 'generation')
ON CONFLICT(key) DO UPDATE SET value = excluded.value;
