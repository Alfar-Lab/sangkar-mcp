import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { describe, it } from 'node:test';
import {
  EDGE_DRAW_ORDER, EDGE_FAMILIES, EDGE_STYLES, GRAPH_PRESETS, edgeFamily, presetId, subgraph,
} from '../src/pages/sangkar/helper.ts';

const node = id => ({ id, kind: 'function', qn: `src/main.ts::${id}`, path: 'src/main.ts', x: 0, y: 0 });
const edge = (source, target, kind, weight = 1) => ({ source, target, kind, weight });
const ids = list => list.map(entry => entry.id);
const pairs = list => list.map(entry => `${entry.source}>${entry.target}:${entry.kind}`);

describe('graph subgraph edge filter', () => {
  const nodes = ['a', 'b', 'c', 'd'].map(node);
  const edges = [
    edge('a', 'b', 'calls'),
    edge('a', 'c', 'contains'),
    edge('c', 'd', 'imports'),
  ];

  it('keeps only the selected family and only the nodes those edges touch', () => {
    // `c` is reached by a containment edge only, so a calls-only view must not draw it.
    const kept = subgraph(nodes, edges, { families: ['calls'], hideDisconnected: true });
    assert.deepEqual(ids(kept.nodes), ['a', 'b']);
    assert.deepEqual(pairs(kept.edges), ['a>b:calls']);
    assert.equal(kept.nodes.length, 2);
    assert.equal(kept.edges.length, 1);
  });

  it('keeps every input node when disconnected nodes stay visible', () => {
    const isolated = [...nodes, node('island')];
    const kept = subgraph(isolated, edges, { families: ['calls'], hideDisconnected: false });
    assert.deepEqual(ids(kept.nodes), ['a', 'b', 'c', 'd', 'island']);
    assert.deepEqual(pairs(kept.edges), ['a>b:calls']);
  });

  it('reads the containment + inheritance preset as structural relations', () => {
    const structural = [
      edge('a', 'b', 'contains'),
      edge('b', 'c', 'inherits'),
      edge('c', 'd', 'implements'),
      edge('a', 'd', 'calls'),
      edge('b', 'd', 'imports'),
    ];
    const kept = subgraph(nodes, structural, { families: ['containment', 'inheritance'], hideDisconnected: false });
    assert.deepEqual(pairs(kept.edges), ['a>b:contains', 'b>c:inherits', 'c>d:implements']);
  });

  it('keeps an unmapped relation only when all four families are selected', () => {
    const unknown = edge('a', 'd', 'mentions');
    assert.deepEqual(subgraph(nodes, [unknown], { families: ['calls'] }).edges, []);
    assert.deepEqual(subgraph(nodes, [unknown], { families: ['containment', 'inheritance', 'imports'] }).edges, []);
    const all = subgraph(nodes, [unknown], { families: EDGE_FAMILIES });
    assert.deepEqual(pairs(all.edges), ['a>d:mentions']);
    // The `all` preset spells the same four families, so a preset click reaches the same edges.
    assert.deepEqual(pairs(subgraph(nodes, [unknown], { families: GRAPH_PRESETS[0].families }).edges), ['a>d:mentions']);
  });

  it('drops an edge whose endpoint is not in the node list', () => {
    const dangling = [edge('a', 'ghost', 'calls'), edge('a', 'b', 'calls')];
    const kept = subgraph(nodes, dangling, { families: ['calls'], hideDisconnected: true });
    assert.deepEqual(pairs(kept.edges), ['a>b:calls']);
    assert.deepEqual(ids(kept.nodes), ['a', 'b']);
  });

  it('preserves input order and identity without mutating the inputs', () => {
    const copy = JSON.parse(JSON.stringify({ nodes, edges }));
    const kept = subgraph(nodes, edges, { families: ['calls', 'imports'], hideDisconnected: false });

    assert.deepEqual(pairs(kept.edges), ['a>b:calls', 'c>d:imports']);
    assert.equal(kept.edges[0], edges[0]);
    assert.equal(kept.edges[1], edges[2]);
    assert.equal(kept.nodes[2], nodes[2]);
    assert.deepEqual(JSON.parse(JSON.stringify({ nodes, edges })), copy);

    assert.deepEqual(subgraph([], [], { families: EDGE_FAMILIES, hideDisconnected: true }), { nodes: [], edges: [] });
    assert.deepEqual(subgraph([], [], { families: EDGE_FAMILIES, hideDisconnected: false }), { nodes: [], edges: [] });
  });

  it('keeps a node whose only relation is a self loop, and keeps no node when that family is off', () => {
    // A self loop cannot be drawn as a spring, but it is a relation: the node is not disconnected, and it
    // stays in the active set as a one-node component.
    const loop = edge('a', 'a', 'calls');
    const kept = subgraph(nodes, [loop], { families: ['calls'], hideDisconnected: true });
    assert.deepEqual(ids(kept.nodes), ['a']);
    assert.deepEqual(pairs(kept.edges), ['a>a:calls']);
    assert.deepEqual(subgraph(nodes, [loop], { families: ['imports'], hideDisconnected: true }), { nodes: [], edges: [] });
  });
});

describe('graph edge families', () => {
  it('maps every server kind to its display family', () => {
    const table = {
      calls: 'calls',
      contains: 'containment',
      inherits: 'inheritance',
      implements: 'inheritance',
      imports: 'imports',
      extends: 'other',
      CALLS: 'other',
      '': 'other',
      toString: 'other',
    };
    for (const [kind, family] of Object.entries(table)) assert.equal(edgeFamily(kind), family, kind);
    assert.equal(edgeFamily(undefined), 'other');
    assert.equal(edgeFamily(null), 'other');
    assert.equal(edgeFamily(7), 'other');
  });

  it('names the preset behind a family set, order-insensitively', () => {
    for (const preset of GRAPH_PRESETS) assert.equal(presetId(preset.families), preset.id);
    assert.equal(presetId(['imports', 'calls', 'inheritance', 'containment']), 'all');
    assert.equal(presetId(['containment', 'inheritance']), 'structure');
    assert.equal(presetId(['calls', 'imports']), null);
    assert.equal(presetId([]), null);
    assert.equal(presetId(['calls', 'nonsense']), 'flow');
  });
});

describe('graph edge styles', () => {
  const families = [...EDGE_FAMILIES, 'other'];

  it('styles every family, and only the families it draws', () => {
    assert.deepEqual(Object.keys(EDGE_STYLES).sort(), [...families].sort());
    assert.deepEqual([...EDGE_DRAW_ORDER].sort(), [...families].sort());
    // `other` is painted first: an unmapped relation must never cover a known one.
    assert.equal(EDGE_DRAW_ORDER[0], 'other');
    assert.equal(EDGE_DRAW_ORDER.at(-1), 'calls');
  });

  it('separates the families by colour and by thickness, never by a dash', () => {
    const tokens = families.map(family => EDGE_STYLES[family].token);
    assert.equal(new Set(tokens).size, tokens.length);
    // Calls are the heaviest line, `other` the lightest, and no two structure families share a width.
    const widths = EDGE_DRAW_ORDER.map(family => EDGE_STYLES[family].width);
    assert.equal(Math.max(...widths), EDGE_STYLES.calls.width);
    assert.equal(Math.min(...widths), EDGE_STYLES.other.width);
    for (let i = 1; i < widths.length; i += 1) assert.ok(widths[i] > widths[i - 1], EDGE_DRAW_ORDER[i]);
  });

  it('keeps every family above the 3:1 a graphical object needs on the canvas', () => {
    // The colour each family is painted at, blended with the alpha it carries, against the canvas token.
    const css = readFileSync(new URL('../src/theme.css', import.meta.url), 'utf8');
    const token = name => {
      const match = css.match(new RegExp(`--color-${name}:\\s*(#[0-9a-fA-F]{6})`));
      assert.ok(match, `theme.css defines --color-${name}`);
      return match[1];
    };
    const channel = hex => {
      const value = parseInt(hex, 16) / 255;
      return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
    };
    const rgb = hex => [1, 3, 5].map(at => hex.slice(at, at + 2));
    const luminance = hex => rgb(hex).reduce((sum, value, at) => sum + [0.2126, 0.7152, 0.0722][at] * channel(value), 0);
    const canvas = token('canvas');
    const blend = (hex, alpha) => '#' + rgb(hex).map((value, at) => Math.round(
      parseInt(value, 16) * alpha + parseInt(rgb(canvas)[at], 16) * (1 - alpha),
    ).toString(16).padStart(2, '0')).join('');
    for (const family of families) {
      const { token: name, alpha } = EDGE_STYLES[family];
      const painted = blend(token(name), alpha);
      const [hi, lo] = [luminance(painted), luminance(canvas)].sort((a, b) => b - a);
      assert.ok((hi + 0.05) / (lo + 0.05) >= 3, `${family} paints at ${painted}, below 3:1 on the canvas`);
    }
  });
});
