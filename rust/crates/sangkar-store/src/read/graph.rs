//! Bounded visual projections from a published graph snapshot.

use rusqlite::{OptionalExtension, params};
use sangkar_core::errors::{AppError, ErrorCode};

use super::coverage::collect;
use super::nodes::{NodeRow, node_from_row, node_select};
use crate::db::Conn;
use crate::migrations::{read_schema_version, schema_version};

pub const MAX_NODES: usize = 5_000;
pub const MAX_EDGES: usize = 10_000;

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
        |r| {
            Ok(ViewportNode {
                id: r.get::<_, i64>(0)?.to_string(),
                kind: r.get(1)?,
                name: r.get(2)?,
                qn: r.get(3)?,
                path: r.get(4)?,
                start_line: r.get(5)?,
                end_line: r.get(6)?,
                x: r.get(7)?,
                y: r.get(8)?,
                degree: r.get(9)?,
            })
        },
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
        |r| {
            Ok(ViewportEdge {
                source: r.get::<_, i64>(0)?.to_string(),
                target: r.get::<_, i64>(1)?.to_string(),
                kind: r.get(2)?,
                weight: r.get(3)?,
            })
        },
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
