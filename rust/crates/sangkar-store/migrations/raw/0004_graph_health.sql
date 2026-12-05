-- Hand-written because `0000_init.sql` is the frozen drizzle-kit capture of the deleted `schema.ts`:
-- a column added after that capture cannot be generated into it, and re-running `drizzle-kit` would
-- rewrite the file every existing `graph.db` was created from. `raw/0002` and `raw/0003` add their
-- columns the same way, one forward-only file per change.
--
-- `ca`/`ce` are afferent and efferent coupling over the dependency kinds only
-- (`calls`, `imports`, `inherits`, `implements`): `contains` is containment and `tested_by` is
-- derived, so neither is a dependency. `instability` is never stored — `ce / (ca + ce)` is computed
-- at read time, and `ca + ce = 0` means not measured rather than `0.0`, which a stored float could
-- not say. `scc_id` is the strongly-connected component the node belongs to (one id per component,
-- stable within a publish) and `in_cycle` is 1 for a component of more than one member or for a
-- self-loop. All four are written once per publish by the indexer's health pass.
--
-- `DEFAULT 0` on the two degrees and on `in_cycle` is what allows a NOT NULL column on a table that
-- already holds rows: SQLite requires a constant default for that, and zero is the honest value
-- until the next publish recomputes every node. `scc_id` stays nullable because a NOT NULL add needs
-- a constant default and no component id is honest as one: a pass that has run gives every node a
-- component — a node with no coupling edge is its own — so only a row migrated from v4 reads NULL,
-- until its next publish.
ALTER TABLE node_metrics ADD COLUMN ca INTEGER NOT NULL DEFAULT 0;
ALTER TABLE node_metrics ADD COLUMN ce INTEGER NOT NULL DEFAULT 0;
ALTER TABLE node_metrics ADD COLUMN scc_id INTEGER;
ALTER TABLE node_metrics ADD COLUMN in_cycle INTEGER NOT NULL DEFAULT 0;

-- `summary(repo)` ranks coupling hotspots by `ca`, and `summary`'s health count and its
-- `detail: health` circular-dependencies list select on `in_cycle`; without these both are a full
-- scan of `node_metrics` on every call.
CREATE INDEX idx_metrics_ca ON node_metrics(ca);
CREATE INDEX idx_metrics_cycle ON node_metrics(in_cycle);
