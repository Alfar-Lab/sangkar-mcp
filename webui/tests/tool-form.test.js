import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  buildArguments,
  fieldsFromSchema,
  groupTools,
  initialValues,
  replayArguments,
} from '../src/pages/sangkar/helper.ts';

// Synthetic schema shaped like the Rust registry output (properties, required, enum, items, bounds).
const schema = {
  type: 'object',
  properties: {
    query: { type: 'string', description: 'Search text.' },
    kind: { type: 'string', enum: ['function', 'class'] },
    budget: { type: 'integer', description: 'Token budget.', default: 2000, minimum: 1, maximum: 9000 },
    paths: { type: 'array', items: { type: 'string' }, default: [] },
    range: { type: 'array', items: { type: 'integer' } },
    mode: { type: 'string', enum: ['full', 'fast'], default: 'full' },
    unresolved: { type: 'array', items: { type: 'string', enum: ['keep', 'drop'] }, default: ['keep'] },
    force: { type: 'boolean', default: false },
    repo: { type: 'string' },
    register: { type: 'boolean', default: true },
  },
  required: ['query'],
};

describe('fieldsFromSchema', () => {
  it('maps kinds and drops repo and register', () => {
    const fields = fieldsFromSchema(schema);
    assert.deepEqual(fields.map(({ name }) => name), ['query', 'kind', 'budget', 'paths', 'range', 'mode', 'unresolved', 'force']);
    const byName = Object.fromEntries(fields.map(field => [field.name, field]));
    assert.equal(byName.query.required, true);
    assert.equal(byName.query.kind, 'string');
    assert.equal(byName.kind.kind, 'enum');
    assert.equal(byName.budget.kind, 'integer');
    assert.equal(byName.budget.min, 1);
    assert.equal(byName.paths.kind, 'string-list');
    assert.equal(byName.range.kind, 'integer-list');
    assert.equal(byName.unresolved.kind, 'enum-list');
    assert.deepEqual(byName.unresolved.options, ['keep', 'drop']);
    assert.equal(byName.force.kind, 'boolean');
  });
});

describe('defaults', () => {
  it('seeds each field from its schema default, empty otherwise', () => {
    const values = initialValues(fieldsFromSchema(schema));
    assert.deepEqual(values, {
      query: '',
      kind: '',
      budget: '2000',
      paths: '',
      range: '',
      mode: 'full',
      unresolved: ['keep'],
      force: false,
    });
  });

  it('omits empty optional fields and sends every filled value', () => {
    const fields = fieldsFromSchema(schema);
    const values = { ...initialValues(fields), query: 'fixture' };
    assert.deepEqual(buildArguments(fields, values), {
      args: { query: 'fixture', budget: 2000, mode: 'full', unresolved: ['keep'], force: false },
    });
  });
});

describe('arrays', () => {
  it('splits comma lists, trims items, and drops empty entries', () => {
    const fields = fieldsFromSchema(schema);
    const values = { ...initialValues(fields), query: 'q', paths: ' src/a.rs , ,src/b.rs ', range: '3, 7' };
    assert.deepEqual(buildArguments(fields, values).args.paths, ['src/a.rs', 'src/b.rs']);
    assert.deepEqual(buildArguments(fields, values).args.range, [3, 7]);
  });

  it('rejects non-integer range items and enum-list values outside the set', () => {
    const fields = fieldsFromSchema(schema);
    const bad = buildArguments(fields, { ...initialValues(fields), query: 'q', range: '3, x' });
    assert.match(bad.errors.range, /whole numbers/);
    const outside = buildArguments(fields, { ...initialValues(fields), query: 'q', unresolved: ['other'] });
    assert.match(outside.errors.unresolved, /listed/);
  });
});

describe('validation', () => {
  it('requires required fields and enforces integer bounds and enums', () => {
    const fields = fieldsFromSchema(schema);
    const result = buildArguments(fields, { ...initialValues(fields), query: '  ', budget: '0', kind: 'module' });
    assert.equal(result.errors.query, 'Required.');
    assert.equal(result.errors.budget, 'Must be at least 1.');
    assert.equal(result.errors.kind, 'Choose a listed value.');
  });

  it('rejects non-whole integers', () => {
    const fields = fieldsFromSchema(schema);
    assert.match(buildArguments(fields, { ...initialValues(fields), query: 'q', budget: '1.5' }).errors.budget, /whole number/);
  });
});

describe('excluded fields', () => {
  it('never builds repo or register even when their values are set', () => {
    const fields = fieldsFromSchema(schema);
    const values = { ...initialValues(fields), query: 'q', repo: 'other', register: true };
    const { args } = buildArguments(fields, values);
    assert.equal('repo' in args, false);
    assert.equal('register' in args, false);
  });
});

describe('cursor replay', () => {
  it('returns original arguments with the cursor and no excluded fields', () => {
    const original = { query: 'fixture', budget: 2000, paths: ['src/a.rs'] };
    const replay = replayArguments(original, 'opaque-token');
    assert.deepEqual(replay, { query: 'fixture', budget: 2000, paths: ['src/a.rs'], cursor: 'opaque-token' });
    assert.deepEqual(original, { query: 'fixture', budget: 2000, paths: ['src/a.rs'] }, 'does not mutate input');
  });

  it('drops repo and register if they reached the stored arguments', () => {
    const replay = replayArguments({ query: 'q', repo: 'other', register: false }, 'next');
    assert.deepEqual(replay, { query: 'q', cursor: 'next' });
  });

  it('returns null when there is no continuation', () => {
    assert.equal(replayArguments({ query: 'q' }, null), null);
    assert.equal(replayArguments({ query: 'q' }, ''), null);
  });
});

describe('groupTools', () => {
  it('groups known tools and keeps unknown tools under Other', () => {
    const groups = groupTools([{ name: 'index' }, { name: 'search' }, { name: 'impact' }, { name: 'future' }]);
    assert.deepEqual(groups.map(({ label, tools }) => [label, tools.map(({ name }) => name)]), [
      ['Query', ['search']],
      ['Change impact', ['impact']],
      ['Index', ['index']],
      ['Other', ['future']],
    ]);
  });
});
