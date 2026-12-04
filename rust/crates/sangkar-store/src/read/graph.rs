//! Bounded visual projections from a published graph snapshot.

use rusqlite::{OptionalExtension, params};
use sangkar_core::errors::{AppError, ErrorCode};

use super::coverage::collect;
use super::nodes::{NodeRow, node_from_row, node_select};
use crate::db::Conn;
use crate::migrations::{read_schema_version, schema_version};

pub const MAX_NODES: usize = 5_000;
pub const MAX_EDGES: usize = 10_000;
/// Caps for the whole published projection. High enough for every edge of one kind plus its
/// endpoints on the reference index, low enough that a defensive bound still exists.
pub const MAX_PROJECTION_NODES: usize = 25_000;
pub const MAX_PROJECTION_EDGES: usize = 80_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

#[derive(Debug)]
pub struct ViewportNode {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qn: String,
    pub path: String,
    pub start_line: i64,
    pub end_line: i64,
    pub x: f64,
    pub y: f64,
    pub degree: i64,
}

#[derive(Debug)]
pub struct ViewportEdge {
    pub source: String,
    pub target: String,
    /// `calls`, `contains`, `inherits`, `implements` or `imports`; the canvas styles each apart.
    pub kind: String,
    pub weight: i64,
}

#[derive(Debug)]
pub struct Viewport {
    pub nodes: Vec<ViewportNode>,
    pub edges: Vec<ViewportEdge>,
    pub generation: Option<String>,
    pub truncated: bool,
    pub edges_truncated: bool,
}

/// The whole published projection: every laid-out node and every aggregated edge, so a client can
/// filter edges by kind and recompute the layout itself instead of asking for a world rectangle.
#[derive(Debug)]
pub struct Projection {
    pub nodes: Vec<ViewportNode>,
    pub edges: Vec<ViewportEdge>,
    pub generation: Option<String>,
    pub nodes_truncated: bool,
    pub edges_truncated: bool,
}

#[derive(Debug)]
pub struct GraphStats {
    pub total_nodes: i64,
    pub total_edges: i64,
    pub bounds: Option<Bounds>,
    pub generation: Option<String>,
}

#[derive(Debug)]
pub struct Neighbor {
    pub node: NodeRow,
    /// The strongest relation in this direction: one node, one drawn line.
    pub kind: String,
    pub weight: i64,
    /// The neighbour's published position, so the canvas can draw a 1-hop line to a node that is
    /// outside the viewport it already holds.
    pub layout: Option<NodeLayout>,
}

/// The published position of one node, so a reader can centre the camera on it without a viewport hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeLayout {
    pub x: f64,
    pub y: f64,
    pub degree: i64,
}

pub struct Neighbors {
    pub node: NodeRow,
    pub layout: Option<NodeLayout>,
    pub incoming: Vec<Neighbor>,
    pub outgoing: Vec<Neighbor>,
    pub generation: Option<String>,
}

// R-Tree bounds round outward to f32; recheck the point in f64 for exact inclusive edges.
const VIEWPORT_NODES: &str = "SELECT n.id, n.kind, n.name, n.qn, f.path, n.start_line, n.end_line,
    l.x, l.y, l.degree FROM node_spatial_idx s
    CROSS JOIN node_layouts l ON l.id = s.id
    JOIN node n ON n.id = l.id JOIN file f ON f.id = n.file_id
    WHERE s.min_x <= ?2 AND s.max_x >= ?1 AND s.min_y <= ?4 AND s.max_y >= ?3
      AND l.x BETWEEN ?1 AND ?2 AND l.y BETWEEN ?3 AND ?4
      AND (?5 = '' OR instr(?5, ',' || n.kind || ',') > 0)
    ORDER BY l.degree DESC, l.id LIMIT ?6";

// A fixed query shape avoids variable limits and one cached statement per viewport size. Calls sort
// first so a truncated payload keeps the informative lines, and weight ranks within a kind.
const VIEWPORT_EDGES: &str = "WITH visible(id) AS MATERIALIZED (SELECT value FROM json_each(?1))
    SELECT e.source, e.target, e.kind, e.weight FROM visible s
    CROSS JOIN graph_edges e ON e.source = s.id
    WHERE e.target IN (SELECT id FROM visible)
    ORDER BY CASE e.kind WHEN 'calls' THEN 0 ELSE 1 END, e.weight DESC, e.kind, e.source, e.target
    LIMIT ?2";

// Unbounded reads for the client-side layout: one row order each, so two calls against the same
// generation differ by nothing but the rows the publisher changed. The `+1` lookahead is bound by
// the caller, exactly as `viewport` does.
const PROJECTION_NODES: &str =
    "SELECT n.id, n.kind, n.name, n.qn, f.path, n.start_line, n.end_line,
    l.x, l.y, l.degree FROM node_layouts l
    JOIN node n ON n.id = l.id JOIN file f ON f.id = n.file_id
    ORDER BY l.id LIMIT ?1";

const PROJECTION_EDGES: &str = "SELECT source, target, kind, weight FROM graph_edges
    ORDER BY source, target, kind LIMIT ?1";

const STATS: &str = "SELECT count(*), (SELECT count(*) FROM graph_edges),
    min(x), max(x), min(y), max(y) FROM node_layouts";
const NODE: &str = concat!(
    "SELECT ",
    node_select!(),
    " FROM node_layouts l JOIN node n ON n.id = l.id",
    " JOIN file f ON f.id = n.file_id WHERE l.id = ?1"
);
const INCOMING: &str = concat!(
    "SELECT ",
    node_select!(),
    ", e.kind AS relation_kind, e.weight, l.x AS layout_x, l.y AS layout_y, l.degree AS layout_degree",
    " FROM graph_edges e",
    " JOIN node n ON n.id = e.source JOIN file f ON f.id = n.file_id",
    " LEFT JOIN node_layouts l ON l.id = n.id",
    " WHERE e.target = ?1",
    " ORDER BY e.weight DESC, CASE e.kind WHEN 'calls' THEN 0 ELSE 1 END, e.source"
);
const OUTGOING: &str = concat!(
    "SELECT ",
    node_select!(),
    ", e.kind AS relation_kind, e.weight, l.x AS layout_x, l.y AS layout_y, l.degree AS layout_degree",
    " FROM graph_edges e",
    " JOIN node n ON n.id = e.target JOIN file f ON f.id = n.file_id",
    " LEFT JOIN node_layouts l ON l.id = n.id",
    " WHERE e.source = ?1",
    " ORDER BY e.weight DESC, CASE e.kind WHEN 'calls' THEN 0 ELSE 1 END, e.target"
);
const LAYOUT: &str = "SELECT x, y, degree FROM node_layouts WHERE id = ?1";

pub fn viewport(
    conn: &Conn,
    bounds: Bounds,
    limit: usize,
    types: &[String],
) -> Result<Viewport, AppError> {
    let generation = generation(conn)?;
    let limit = limit.clamp(1, MAX_NODES);
    let filter = if types.is_empty() {
        String::new()
    } else {
        format!(",{},", types.join(","))
    };
    let mut nodes = collect(
        conn.prepared("graph.viewport.nodes", |db| {
            db.prepare_cached(VIEWPORT_NODES)
        })?,
        params![
            bounds.min_x,
            bounds.max_x,
            bounds.min_y,
            bounds.max_y,
            filter,
            (limit + 1) as i64
        ],
        "viewport nodes",
        viewport_node,
    )?;
    let truncated = nodes.len() > limit;
    nodes.truncate(limit);
    let ids = format!(
        "[{}]",
        nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut edges = collect(
        conn.prepared("graph.viewport.edges", |db| {
            db.prepare_cached(VIEWPORT_EDGES)
        })?,
        params![ids, (MAX_EDGES + 1) as i64],
        "viewport edges",
        viewport_edge,
    )?;
    let edges_truncated = edges.len() > MAX_EDGES;
    edges.truncate(MAX_EDGES);
    Ok(Viewport {
        nodes,
        edges,
        generation,
        truncated,
        edges_truncated,
    })
}

/// Every laid-out node and every aggregated edge, with one flag per list saying whether its cap cut
/// it. A node without a published layout cannot be drawn, so `node_layouts` drives the node read.
pub fn projection(conn: &Conn) -> Result<Projection, AppError> {
    let generation = generation(conn)?;
    let mut nodes = collect(
        conn.prepared("graph.projection.nodes", |db| {
            db.prepare_cached(PROJECTION_NODES)
        })?,
        params![(MAX_PROJECTION_NODES + 1) as i64],
        "projection nodes",
        viewport_node,
    )?;
    let nodes_truncated = nodes.len() > MAX_PROJECTION_NODES;
    nodes.truncate(MAX_PROJECTION_NODES);
    let mut edges = collect(
        conn.prepared("graph.projection.edges", |db| {
            db.prepare_cached(PROJECTION_EDGES)
        })?,
        params![(MAX_PROJECTION_EDGES + 1) as i64],
        "projection edges",
        viewport_edge,
    )?;
    let edges_truncated = edges.len() > MAX_PROJECTION_EDGES;
    edges.truncate(MAX_PROJECTION_EDGES);
    Ok(Projection {
        nodes,
        edges,
        generation,
        nodes_truncated,
        edges_truncated,
    })
}

/// The ten columns [`PROJECTION_NODES`] and [`VIEWPORT_NODES`] select, in that order; one mapper so
/// the two payloads cannot drift apart.
fn viewport_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<ViewportNode> {
    Ok(ViewportNode {
        id: row.get::<_, i64>(0)?.to_string(),
        kind: row.get(1)?,
        name: row.get(2)?,
        qn: row.get(3)?,
        path: row.get(4)?,
        start_line: row.get(5)?,
        end_line: row.get(6)?,
        x: row.get(7)?,
        y: row.get(8)?,
        degree: row.get(9)?,
    })
}

/// The four columns [`PROJECTION_EDGES`] and [`VIEWPORT_EDGES`] select, in that order.
fn viewport_edge(row: &rusqlite::Row<'_>) -> rusqlite::Result<ViewportEdge> {
    Ok(ViewportEdge {
        source: row.get::<_, i64>(0)?.to_string(),
        target: row.get::<_, i64>(1)?.to_string(),
        kind: row.get(2)?,
        weight: row.get(3)?,
    })
}

pub fn stats(conn: &Conn) -> Result<GraphStats, AppError> {
    let generation = generation(conn)?;
    conn.prepared("graph.stats", |db| db.prepare_cached(STATS))?
        .query_row([], |r| {
            let bounds = if let Some(min_x) = r.get(2)? {
                Some(Bounds {
                    min_x,
                    max_x: r.get(3)?,
                    min_y: r.get(4)?,
                    max_y: r.get(5)?,
                })
            } else {
                None
            };
            Ok(GraphStats {
                total_nodes: r.get(0)?,
                total_edges: r.get(1)?,
                bounds,
                generation,
            })
        })
        .map_err(|err| AppError::internal(format!("reading graph stats: {err}")))
}

pub fn neighbors(conn: &Conn, id: i64) -> Result<Option<Neighbors>, AppError> {
    let generation = generation(conn)?;
    let node = conn
        .prepared("graph.neighbors.node", |db| db.prepare_cached(NODE))?
        .query_row([id], node_from_row)
        .optional()
        .map_err(|err| AppError::internal(format!("reading graph node: {err}")))?;
    let Some(node) = node else { return Ok(None) };
    let layout = conn
        .prepared("graph.neighbors.layout", |db| db.prepare_cached(LAYOUT))?
        .query_row([id], |r| {
            Ok(NodeLayout {
                x: r.get(0)?,
                y: r.get(1)?,
                degree: r.get(2)?,
            })
        })
        .optional()
        .map_err(|err| AppError::internal(format!("reading graph node layout: {err}")))?;
    let read = |key, sql| {
        collect(
            conn.prepared(key, |db| db.prepare_cached(sql))?,
            [id],
            key,
            |r| {
                Ok(Neighbor {
                    node: node_from_row(r)?,
                    kind: r.get("relation_kind")?,
                    weight: r.get("weight")?,
                    layout: layout_of(r)?,
                })
            },
        )
    };
    Ok(Some(Neighbors {
        node,
        layout,
        incoming: heaviest(read("graph.neighbors.incoming", INCOMING)?),
        outgoing: heaviest(read("graph.neighbors.outgoing", OUTGOING)?),
        generation,
    }))
}

/// One line per neighbour, whichever relation is strongest: a pair can hold a call and an import at
/// the same time, and rows arrive weight-first so the first id seen already is that relation.
fn heaviest(rows: Vec<Neighbor>) -> Vec<Neighbor> {
    let mut seen = std::collections::HashSet::new();
    rows.into_iter()
        .filter(|neighbor| seen.insert(neighbor.node.id))
        .collect()
}

/// The `layout_x`/`layout_y`/`layout_degree` columns a neighbour select appends, absent for a node
/// the published layout does not hold yet.
fn layout_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<NodeLayout>> {
    let Some(x) = row.get::<_, Option<f64>>("layout_x")? else {
        return Ok(None);
    };
    Ok(Some(NodeLayout {
        x,
        y: row.get("layout_y")?,
        degree: row.get("layout_degree")?,
    }))
}

fn generation(conn: &Conn) -> Result<Option<String>, AppError> {
    let not_ready = || {
        AppError::new(ErrorCode::BOOTSTRAPPING, "Graph layout not indexed yet")
            .with_hint("Run the Sangkar indexer to publish the graph layout")
    };
    if read_schema_version(conn.connection()) < schema_version() {
        return Err(not_ready());
    }
    conn.prepared("graph.generation", |db| {
        db.prepare_cached("SELECT value FROM meta WHERE key = ?1")
    })?
    .query_row([crate::schema::META_GRAPH_LAYOUT_GENERATION], |r| r.get(0))
    .optional()
    .map_err(|err| AppError::internal(format!("reading graph generation: {err}")))?
    .map(Some)
    .ok_or_else(not_ready)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{ErrorCode, projection};
    use crate::db::{Conn, open_reader};
    use crate::migrate::migrate;
    use crate::publish::stage_path;

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// Two laid-out symbols and three relations of two kinds, migrated through the same runner a
    /// published store uses. The layout rows are inserted in descending id order so an answer that
    /// skipped `ORDER BY l.id` would come back reversed.
    fn fixture() -> (Fixture, Conn) {
        let path = stage_path(&std::env::temp_dir().join("sangkar-graph-projection.db"))
            .expect("unique fixture path");
        let fixture = Fixture(path);
        let mut writer = rusqlite::Connection::open(&fixture.0).expect("open fixture writer");
        migrate(&mut writer).expect("migrate the fixture");
        writer
            .execute_batch(
                "INSERT INTO meta (key, value) VALUES ('graph_layout_generation', 'gen-1');
                 INSERT INTO file (id, path, language, sha256, size, line_count, parse_status, indexed_generation)
                 VALUES (1, 'src/a.rs', 'rust', 'hash', 40, 9, 'ok', 'gen-1');
                 INSERT INTO node (id, file_id, kind, name, qn, start_line, end_line) VALUES
                     (1, 1, 'function', 'main', 'src/a.rs::main', 1, 3),
                     (2, 1, 'function', 'helper', 'src/a.rs::helper', 5, 9);
                 INSERT INTO node_layouts (id, x, y, degree) VALUES
                     (2, 3.5, 4.5, 1),
                     (1, -1.5, 2.25, 2);
                 INSERT INTO graph_edges (source, target, kind, weight) VALUES
                     (2, 1, 'calls', 1),
                     (1, 2, 'imports', 2),
                     (1, 2, 'calls', 3);",
            )
            .expect("seed the fixture");
        writer.close().expect("close the fixture writer");
        let reader = open_reader(&fixture.0).expect("open the fixture reader");
        (fixture, reader)
    }

    fn edges(rows: &[super::ViewportEdge]) -> Vec<(&str, &str, &str, i64)> {
        rows.iter()
            .map(|e| {
                (
                    e.source.as_str(),
                    e.target.as_str(),
                    e.kind.as_str(),
                    e.weight,
                )
            })
            .collect()
    }

    #[test]
    fn projection_returns_every_node_and_edge_in_its_published_order() {
        let (_fixture, conn) = fixture();
        let found = projection(&conn).expect("read the projection");

        assert_eq!(found.generation.as_deref(), Some("gen-1"));
        assert!(!found.nodes_truncated);
        assert!(!found.edges_truncated);

        let nodes: Vec<_> = found
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.name.as_str()))
            .collect();
        assert_eq!(nodes, [("1", "main"), ("2", "helper")]);
        let first = &found.nodes[0];
        assert_eq!(first.kind, "function");
        assert_eq!(first.qn, "src/a.rs::main");
        assert_eq!(first.path, "src/a.rs");
        assert_eq!((first.start_line, first.end_line), (1, 3));
        assert_eq!((first.x, first.y, first.degree), (-1.5, 2.25, 2));

        assert_eq!(
            edges(&found.edges),
            [
                ("1", "2", "calls", 3),
                ("1", "2", "imports", 2),
                ("2", "1", "calls", 1),
            ]
        );
    }

    #[test]
    fn an_unpublished_layout_is_not_ready() {
        let path = stage_path(&std::env::temp_dir().join("sangkar-graph-projection-empty.db"))
            .expect("unique fixture path");
        let fixture = Fixture(path);
        let mut writer = rusqlite::Connection::open(&fixture.0).expect("open fixture writer");
        migrate(&mut writer).expect("migrate the fixture");
        writer.close().expect("close the fixture writer");
        let conn = open_reader(&fixture.0).expect("open the fixture reader");

        let error = projection(&conn).expect_err("a store with no layout has no projection");
        assert_eq!(error.code, ErrorCode::BOOTSTRAPPING);
    }
}
