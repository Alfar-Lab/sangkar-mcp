// Pure form model for WebUI tool descriptors: schema to fields, defaults, argument building and
// cursor replay. No DOM and no network. `repo` is never a form field (the URL selects the project),
// and `register` is never offered (the WebUI never registers a repository).

export const EXCLUDED_FIELDS = Object.freeze(['repo', 'register']);
const EXCLUDED = new Set(EXCLUDED_FIELDS);
const WHOLE_NUMBER = /^-?\d+$/;

export function fieldsFromSchema(schema) {
  const properties = schema?.properties ?? {};
  const required = new Set(Array.isArray(schema?.required) ? schema.required : []);
  return Object.entries(properties)
    .filter(([name]) => !EXCLUDED.has(name))
    .map(([name, property]) => describeField(name, property ?? {}, required.has(name)));
}

function describeField(name, property, required) {
  const field = {
    name,
    required,
    description: typeof property.description === 'string' ? property.description : '',
    default: property.default,
    min: property.minimum,
    max: property.maximum,
  };
  if (property.type === 'array') {
    const items = property.items ?? {};
    if (Array.isArray(items.enum)) return { ...field, kind: 'enum-list', options: items.enum };
    return { ...field, kind: items.type === 'integer' ? 'integer-list' : 'string-list' };
  }
  if (Array.isArray(property.enum)) return { ...field, kind: 'enum', options: property.enum };
  if (property.type === 'integer') return { ...field, kind: 'integer' };
  if (property.type === 'boolean') return { ...field, kind: 'boolean' };
  return { ...field, kind: 'string' };
}

// Raw UI state per field: text for text-like kinds, boolean, enum string, or string[] for enum-list.
export function initialValues(fields) {
  return Object.fromEntries(fields.map(field => [field.name, initialValue(field)]));
}

function initialValue(field) {
  const { default: value } = field;
  switch (field.kind) {
    case 'boolean':
      return value === true;
    case 'enum-list':
      return Array.isArray(value) ? [...value] : [];
    case 'integer-list':
    case 'string-list':
      return Array.isArray(value) ? value.join(', ') : '';
    default:
      return value === undefined || value === null ? '' : String(value);
  }
}

// Returns { args } with only the fields to send, or { errors } keyed by field name.
// Empty optional fields are omitted so the server applies its own defaults.
export function buildArguments(fields, values) {
  const args = {};
  const errors = {};
  for (const field of fields) {
    if (EXCLUDED.has(field.name)) continue;
    const parsed = parseValue(field, values[field.name]);
    if (parsed.error) errors[field.name] = parsed.error;
    else if (parsed.value !== undefined) args[field.name] = parsed.value;
  }
  return Object.keys(errors).length ? { errors } : { args };
}

function parseValue(field, raw) {
  switch (field.kind) {
    case 'boolean':
      return { value: raw === true };
    case 'integer':
      return parseInteger(field, String(raw ?? '').trim());
    case 'integer-list': {
      const parts = splitList(raw);
      if (!parts.length) return absent(field);
      if (!parts.every(part => WHOLE_NUMBER.test(part))) return { error: 'Enter whole numbers separated by commas.' };
      return { value: parts.map(Number) };
    }
    case 'string-list': {
      const parts = splitList(raw);
      return parts.length ? { value: parts } : absent(field);
    }
    case 'enum': {
      if (raw === '' || raw === undefined || raw === null) return absent(field);
      return field.options.includes(raw) ? { value: raw } : { error: 'Choose a listed value.' };
    }
    case 'enum-list': {
      const picked = Array.isArray(raw) ? raw : [];
      if (!picked.length) return absent(field);
      return picked.every(item => field.options.includes(item)) ? { value: picked } : { error: 'Choose listed values.' };
    }
    default: {
      const text = String(raw ?? '').trim();
      return text ? { value: text } : absent(field);
    }
  }
}

function parseInteger(field, text) {
  if (!text) return absent(field);
  if (!WHOLE_NUMBER.test(text)) return { error: 'Enter a whole number.' };
  const value = Number(text);
  if (!Number.isSafeInteger(value)) return { error: 'Number is too large.' };
  if (field.min !== undefined && value < field.min) return { error: `Must be at least ${field.min}.` };
  if (field.max !== undefined && value > field.max) return { error: `Must be at most ${field.max}.` };
  return { value };
}

function splitList(raw) {
  return String(raw ?? '').split(',').map(part => part.trim()).filter(Boolean);
}

function absent(field) {
  return field.required ? { error: 'Required.' } : {};
}

// Continue a paged result: the original arguments with the new cursor. Null when there is no cursor.
export function replayArguments(args, next) {
  if (typeof next !== 'string' || !next) return null;
  const replay = structuredClone(args);
  for (const name of EXCLUDED_FIELDS) delete replay[name];
  replay.cursor = next;
  return replay;
}

export function isEnvelope(value) {
  return value !== null && typeof value === 'object' &&
    typeof value.status === 'string' && typeof value.summary === 'string';
}

// JSON fallback for any payload shape.
export function payloadText(payload) {
  return JSON.stringify(payload ?? null, null, 2);
}

// Compact single-line JSON for the raw output mode.
export function rawText(payload) {
  return JSON.stringify(payload ?? null);
}

// Display groups for the workbench. The daemon publishes no categories, so these are UI-only labels;
// a tool missing from this table lands in "Other" instead of being hidden.
const TOOL_GROUPS = [
  ['Query', ['status', 'summary', 'search', 'trace', 'expand']],
  ['Change impact', ['impact']],
  ['Index', ['index']],
];

export function groupTools(tools) {
  const known = new Map(TOOL_GROUPS.flatMap(([label, names]) => names.map(name => [name, label])));
  const groups = new Map(TOOL_GROUPS.map(([label]) => [label, []]));
  groups.set('Other', []);
  for (const tool of tools) groups.get(known.get(tool.name) ?? 'Other').push(tool);
  return [...groups].filter(([, items]) => items.length > 0).map(([label, items]) => ({ label, tools: items }));
}

export const GRAPH_KINDS = Object.freeze(['file', 'module', 'class', 'function', 'method', 'test', 'endpoint']);
export const GRAPH_CELL = { width: 92, height: 66 };

// Stable, non-overlapping positions in file/ID order; no force simulation on the main thread.
export function overviewLayout(nodes, edges) {
  const ordered = [...nodes].sort((a, b) => a.file.localeCompare(b.file) || a.id - b.id);
  const columns = Math.max(1, Math.ceil(Math.sqrt(ordered.length)));
  const width = columns * GRAPH_CELL.width;
  const height = Math.ceil(ordered.length / columns) * GRAPH_CELL.height;
  const byId = new Map();
  const byQn = new Map();
  ordered.forEach((node, index) => {
    byId.set(node.id, index);
    byQn.set(node.qn, index);
  });
  const links = [];
  const adjacent = new Map();
  for (const { src, dst } of edges) {
    const a = byId.get(src);
    const b = byId.get(dst);
    if (a === undefined || b === undefined) continue;
    const link = [a, b];
    links.push(link);
    for (const index of a === b ? [a] : [a, b]) {
      if (!adjacent.has(index)) adjacent.set(index, []);
      adjacent.get(index).push(link);
    }
  }
  return { nodes: ordered, edges: links, byQn, adjacent, columns, width, height };
}

export function graphPoint(layout, index) {
  return {
    x: (index % layout.columns + 0.5) * GRAPH_CELL.width,
    y: (Math.floor(index / layout.columns) + 0.5) * GRAPH_CELL.height - 6,
  };
}

export const GRAPH_DEPTH = 1;

// Exact qualified name selects the symbol; the file becomes a repo-relative prefix filter.
export function traceArguments({ qn, file }) {
  return { query: qn, path: file, depth: GRAPH_DEPTH };
}

// Flattens grouped trace rows into one row per neighbour, keeping edge direction and type.
export function neighbourRows(payload) {
  const rows = [];
  for (const [side, groups] of [['in', payload?.in], ['out', payload?.out]]) {
    if (!Array.isArray(groups)) continue;
    for (const group of groups) {
      if (!Array.isArray(group?.items)) continue;
      for (const item of group.items) {
        rows.push({ side, edge: String(group.edge ?? ''), tier: String(group.tier ?? ''), item });
      }
    }
  }
  return rows;
}

// Maps a tool envelope to one display state. Transport failures are handled by the caller.
export function graphState(envelope) {
  const { status, totals = {}, coverage = {}, read_status: read = {}, truncated, truncation_reason: reason } = envelope;
  const notes = [];
  if (coverage.complete === false) {
    notes.push(`Incomplete coverage: ${coverage.not_indexed?.length ?? 0} not indexed, ${coverage.failed ?? 0} failed.`);
  }
  if (truncated) notes.push(`Truncated${reason ? ` (${reason})` : ''}: showing the rows returned.`);
  if (coverage.unresolved_edges > 0) notes.push(String(coverage.unresolved_edges) + ' unresolved edges in scope.');
  if (read.stale) notes.push(`Index is stale${read.stale_reason ? `: ${read.stale_reason}` : '.'}`);
  const candidates = Array.isArray(envelope.payload?.candidates) ? envelope.payload.candidates
    : Array.isArray(envelope.payload?.near_misses) ? envelope.payload.near_misses : [];
  if (status === 'ok') {
    const rows = neighbourRows(envelope.payload);
    return { kind: 'ok', node: envelope.payload?.node ?? null, rows, notes, totals };
  }
  if (status === 'ambiguous') return { kind: 'ambiguous', candidates, notes, totals };
  if (status === 'not_found') return { kind: 'not_found', candidates, notes, totals };
  if (status === 'bootstrapping') return { kind: 'bootstrapping', summary: envelope.summary, notes };
  return { kind: 'error', summary: envelope.error?.message || envelope.summary || 'Trace failed.', notes };
}

export function symbolName(symbol) {
  const name = symbol.qn?.split('::').slice(1).join('::');
  return name || symbol.name || symbol.qn || '';
}

// Directory nodes from exact graph-relative paths. Input order is kept; directories and files stay separate.
export function buildDirectoryTree(files) {
  const root = { name: '', path: '', dirs: new Map(), files: [] };
  for (const file of files) {
    let node = root;
    for (const part of file.path.split('/').slice(0, -1)) {
      if (!node.dirs.has(part)) {
        node.dirs.set(part, { name: part, path: node.path ? `${node.path}/${part}` : part, dirs: new Map(), files: [] });
      }
      node = node.dirs.get(part);
    }
    node.files.push(file);
  }
  return root;
}

// Nested symbols from parent_id across merged pages. A symbol whose parent is absent, or sits in a
// parent cycle, is shown at top level instead of being dropped.
export function buildSymbolTree(symbols) {
  const byId = new Map(symbols.map(symbol => [symbol.id, symbol]));
  const ordered = [...symbols].sort((a, b) => a.line - b.line || a.id - b.id);
  const children = new Map();
  const roots = [];
  for (const symbol of ordered) {
    const parent = symbol.parent_id;
    if (parent !== null && parent !== symbol.id && byId.has(parent)) {
      if (!children.has(parent)) children.set(parent, []);
      children.get(parent).push(symbol);
    } else {
      roots.push(symbol);
    }
  }
  const seen = new Set();
  const build = symbol => {
    seen.add(symbol.id);
    const nested = [];
    for (const child of children.get(symbol.id) ?? []) {
      if (!seen.has(child.id)) nested.push(build(child));
    }
    return { symbol, children: nested };
  };
  const tree = roots.map(build);
  for (const symbol of ordered) {
    if (!seen.has(symbol.id)) tree.push(build(symbol));
  }
  return tree;
}

export function mergeEntries(current, incoming, key) {
  const merged = new Map(current.map(entry => [entry[key], entry]));
  for (const entry of incoming) merged.set(entry[key], entry);
  return [...merged.values()];
}

export function basename(path) {
  return path.slice(path.lastIndexOf('/') + 1);
}
