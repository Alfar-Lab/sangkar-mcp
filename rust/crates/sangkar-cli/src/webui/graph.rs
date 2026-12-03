//! Viewport, stats and neighbor payloads from the published graph layout. Store owns all SQL;
//! this module maps store rows to the JSON contract. IDs leave as strings.

use sangkar_core::config::AppConfig;
use sangkar_core::errors::{AppError, ErrorCode};
use sangkar_store::read::graph::{Bounds, GraphStats, Neighbor, Neighbors, Viewport};
use sangkar_store::read::nodes::NodeRow;
use sangkar_store::read::reader::SqliteReader;
use serde_json::{Value, json};

use super::api::{ApiError, ViewportQuery};
use crate::mcp::{Opened, opened};

/// Store reports an old or unpublished layout as `BOOTSTRAPPING`; the API answers 409 `not_indexed`.
fn map_error(error: AppError) -> ApiError {
    if error.code == ErrorCode::BOOTSTRAPPING {
        ApiError::NotIndexed
    } else {
        ApiError::Internal
    }
}

/// Opens the published store the same way the tree does; anything but a ready store is not indexed.
fn with_store<T>(
    config: &AppConfig,
    read: impl FnOnce(&SqliteReader) -> Result<T, AppError>,
) -> Result<T, ApiError> {
    match opened(config) {
        Opened::Ready { store, .. } => read(store.reader()).map_err(map_error),
        Opened::Absent(_) => Err(ApiError::NotIndexed),
        Opened::Refused { .. } => Err(ApiError::Internal),
    }
}

pub fn viewport(config: &AppConfig, query: &ViewportQuery) -> Result<Value, ApiError> {
    let page = with_store(config, |reader| {
        reader.graph_viewport(query.bounds, query.limit, &query.types)
    })?;
    Ok(viewport_json(&page))
}

pub fn stats(config: &AppConfig) -> Result<Value, ApiError> {
    let stats = with_store(config, |reader| reader.graph_stats())?;
    Ok(stats_json(&stats))
}

pub fn neighbors(config: &AppConfig, id: i64) -> Result<Value, ApiError> {
    let found = with_store(config, |reader| reader.graph_neighbors(id))?;
    found.as_ref().map(neighbors_json).ok_or(ApiError::NotFound)
}

fn bounds_json(bounds: &Bounds) -> Value {
    json!({"min_x": bounds.min_x, "max_x": bounds.max_x, "min_y": bounds.min_y, "max_y": bounds.max_y})
}

fn viewport_json(page: &Viewport) -> Value {
    let nodes: Vec<Value> = page
        .nodes
        .iter()
        .map(|n| {
            json!({
                "id": n.id, "kind": n.kind, "name": n.name, "qn": n.qn, "path": n.path,
                "start_line": n.start_line, "end_line": n.end_line, "x": n.x, "y": n.y,
                "degree": n.degree,
            })
        })
        .collect();
    let edges: Vec<Value> = page
        .edges
        .iter()
        .map(
            |e| json!({"source": e.source, "target": e.target, "kind": e.kind, "weight": e.weight}),
        )
        .collect();
    json!({
        "nodes": nodes, "edges": edges, "generation": page.generation,
        "truncated": page.truncated, "edges_truncated": page.edges_truncated,
    })
}

fn stats_json(stats: &GraphStats) -> Value {
    json!({
        "total_nodes": stats.total_nodes,
        "total_edges": stats.total_edges,
        "bounds": stats.bounds.as_ref().map_or(Value::Null, bounds_json),
        "generation": stats.generation,
    })
}

fn neighbors_json(found: &Neighbors) -> Value {
    // The focused node carries its layout so the dashboard can centre the camera on a symbol chosen
    // A 1-hop line needs both ends: the focus and every neighbour carry their published position,
    // including neighbours outside the viewport the client currently holds.
    let mut node = symbol_json(&found.node);
    if let Some(layout) = &found.layout {
        node["x"] = json!(layout.x);
        node["y"] = json!(layout.y);
        node["degree"] = json!(layout.degree);
    }
    json!({
        "node": node,
        "incoming": found.incoming.iter().map(neighbor_json).collect::<Vec<_>>(),
        "outgoing": found.outgoing.iter().map(neighbor_json).collect::<Vec<_>>(),
        "generation": found.generation,
    })
}

fn neighbor_json(neighbor: &Neighbor) -> Value {
    let mut node = symbol_json(&neighbor.node);
    if let Some(layout) = &neighbor.layout {
        node["x"] = json!(layout.x);
        node["y"] = json!(layout.y);
        node["degree"] = json!(layout.degree);
    }
    json!({"node": node, "kind": neighbor.kind, "weight": neighbor.weight})
}

fn symbol_json(node: &NodeRow) -> Value {
    json!({
        "id": node.id.to_string(),
        "file_id": node.file_id.to_string(),
        "path": node.path,
        "parent_id": node.parent_id.map(|id| id.to_string()),
        "kind": node.kind,
        "subkind": node.subkind,
        "name": node.name,
        "qn": node.qn,
        "start_line": node.start_line,
        "end_line": node.end_line,
        "signature": node.signature,
        "docstring": node.docstring,
        "is_test": node.is_test,
        "props": node.props,
    })
}
