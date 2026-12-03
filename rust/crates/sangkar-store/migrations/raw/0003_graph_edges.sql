-- The canvas draws structure as well as calls: containment, inheritance, implementation and imports
-- pull a file's symbols into one cluster, so they belong in the same table the viewport reads.
-- One row per (source, target, kind): a duplicate call site adds occurrences to `weight`, and a
-- relation that can appear once (containment) keeps weight 1.
DROP TABLE graph_call_edges;

CREATE TABLE graph_edges (
    source INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
    target INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    weight INTEGER NOT NULL CHECK (weight > 0),
    PRIMARY KEY (source, target, kind)
) WITHOUT ROWID;
CREATE INDEX idx_graph_edges_target ON graph_edges(target, source, kind);

-- A no-change run against a graph published before this migration still has no rows here, so it
-- must index once to fill the new table.
INSERT INTO meta(key, value)
SELECT 'rebuild_required', '1' WHERE EXISTS (SELECT 1 FROM meta WHERE key = 'generation')
ON CONFLICT(key) DO UPDATE SET value = excluded.value;
