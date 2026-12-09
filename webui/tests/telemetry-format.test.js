import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  activeDays,
  calendarDays,
  clock,
  comparisonWindow,
  deltaPercent,
  eventCounts,
  filterExecutions,
  filterFunctionRows,
  functionRows,
  functionSurfaceCounts,
  localDate,
  localStamp,
  relativeTo,
  sortFunctionRows,
  statusClass,
  successRate,
  surfaceOf,
  windowStartDate,
} from '../src/pages/telemetry/helper.ts';

// A fixed local instant: 2026-12-02 13:45 on the host's calendar. Built with local constructors and
// asserted against local dates, so every expectation below holds in any zone. Synthetic records only;
// nothing here reads the wall clock or a DOM.
const NOW = new Date(2026, 11, 2, 13, 45);
const NOW_MS = NOW.getTime();

// The date `days` back, derived with calendar arithmetic the way the page does it.
const back = (days, from = NOW) => {
  const at = new Date(from);
  at.setDate(at.getDate() - days);
  return localDate(at);
};

describe('localDate', () => {
  it('reads the local calendar from a Date and from a millisecond reading', () => {
    assert.equal(localDate(new Date(2026, 11, 2, 13, 45)), '2026-12-02');
    assert.equal(localDate(NOW_MS), '2026-12-02');
  });

  it('keeps the instant\'s own date at the edges of the local day', () => {
    assert.equal(localDate(new Date(2026, 11, 2, 23, 59, 59)), '2026-12-02');
    assert.equal(localDate(new Date(2026, 11, 2, 0, 0, 0)), '2026-12-02');
    assert.equal(localDate(new Date(2026, 0, 1, 0, 0, 1)), '2026-01-01');
  });
});

describe('localStamp', () => {
  it('zero-pads every field and carries no zone label', () => {
    assert.equal(localStamp(new Date(2026, 0, 2, 3, 4, 5)), '2026-01-02 03:04:05');
    assert.equal(localStamp(new Date(2026, 9, 2, 3, 4, 5).getTime()), '2026-10-02 03:04:05');
    assert.equal(localStamp(NOW).includes('UTC'), false);
  });

  it('renders a missing or unparsable instant as an em dash', () => {
    assert.equal(localStamp(null), '—');
    assert.equal(localStamp(undefined), '—');
    assert.equal(localStamp('not a date'), '—');
  });
});

describe('clock', () => {
  it('is the local stamp, with no zone label', () => {
    const at = new Date(2026, 11, 2, 13, 45, 9).getTime();
    assert.equal(clock(at), localStamp(at));
    assert.equal(clock(at), '2026-12-02 13:45:09');
    assert.equal(clock(at).includes('UTC'), false);
  });

  it('renders a missing instant as an em dash', () => {
    assert.equal(clock(null), '—');
    assert.equal(clock(undefined), '—');
  });
});

describe('comparisonWindow', () => {
  it('doubles each preset so the previous period is the difference', () => {
    assert.equal(comparisonWindow('1d'), '2d');
    assert.equal(comparisonWindow('7d'), '14d');
    assert.equal(comparisonWindow('30d'), '60d');
  });

  it('answers null for a window without a comparison', () => {
    assert.equal(comparisonWindow('2d'), null);
    assert.equal(comparisonWindow(''), null);
    assert.equal(comparisonWindow(undefined), null);
  });
});

describe('calendarDays', () => {
  it('covers the whole server window: N days plus today', () => {
    const days = calendarDays(7, NOW);
    assert.equal(days.length, 8, 'a 7d window spans eight local dates');
    assert.equal(days[0], windowStartDate(7, NOW));
    assert.equal(days[0], back(7));
    assert.equal(days.at(-1), localDate(NOW));
  });

  it('returns ascending, consecutive, duplicate-free local dates', () => {
    const days = calendarDays(7, NOW);
    assert.deepEqual(days, [
      '2026-11-25',
      '2026-11-26',
      '2026-11-27',
      '2026-11-28',
      '2026-11-29',
      '2026-11-30',
      '2026-12-01',
      '2026-12-02',
    ]);
    for (let index = 1; index < days.length; index += 1) {
      const [year, month, day] = days[index - 1].split('-').map(Number);
      const next = new Date(year, month - 1, day, 12);
      next.setDate(next.getDate() + 1);
      assert.equal(days[index], localDate(next), `${days[index - 1]} plus one calendar day`);
      assert.ok(days[index] > days[index - 1], 'strictly ascending');
    }
    assert.equal(new Set(days).size, days.length, 'no duplicate date');
    assert.equal(calendarDays(1, NOW).length, 2);
    assert.equal(calendarDays(30, NOW).length, 31);
  });

  it('steps the calendar rather than 86 400 000 ms, so a DST change cannot shift a date', () => {
    // January and December windows bracket the transition of either hemisphere, and a zone with a
    // 30-minute shift (Lord Howe) lands mid-hour: adding milliseconds would duplicate or skip a date.
    for (const start of [new Date(2026, 0, 15, 13, 45), new Date(2026, 11, 15, 13, 45)]) {
      const days = calendarDays(30, start);
      assert.equal(days.length, 31);
      assert.equal(days[0], back(30, start));
      assert.equal(days.at(-1), localDate(start));
      assert.equal(new Set(days).size, days.length, 'no duplicate across the shift');
      for (let index = 1; index < days.length; index += 1) assert.ok(days[index] > days[index - 1]);
    }
  });

  it('floors the start at local midnight, not at the current time of day', () => {
    const late = new Date(2026, 11, 2, 23, 59, 59);
    assert.equal(calendarDays(1, late).at(-1), localDate(late));
    assert.equal(calendarDays(1, late).at(-1), '2026-12-02');
    assert.equal(calendarDays(1, late)[0], windowStartDate(1, late));
    assert.equal(calendarDays(1, late)[0], '2026-12-01');
  });
});

describe('activeDays', () => {
  it('fills a day the report omits with zero calls and no statuses', () => {
    const dates = calendarDays(7, NOW);
    const recorded = dates.at(-2);
    const omitted = dates[1];
    const summary = { days: [{ date: recorded, calls: 4, statuses: { ok: 3, busy: 1 } }] };
    const days = activeDays(summary, 7, NOW);
    assert.equal(days.length, 8);
    assert.deepEqual(days.find(day => day.date === recorded), {
      date: recorded,
      calls: 4,
      statuses: { ok: 3, busy: 1 },
    });
    assert.deepEqual(days.find(day => day.date === omitted), { date: omitted, calls: 0, statuses: {} });
  });

  it('orders by the calendar even when the report lists days out of order', () => {
    const dates = calendarDays(7, NOW);
    const summary = {
      days: [
        { date: dates[7], calls: 2, statuses: { ok: 2 } },
        { date: dates[5], calls: 5, statuses: { ok: 5 } },
      ],
    };
    const days = activeDays(summary, 7, NOW);
    assert.deepEqual(days.map(day => day.date), dates);
    assert.deepEqual(days.map(day => day.calls), [0, 0, 0, 0, 0, 5, 0, 2]);
  });

  it('survives a summary without a days array', () => {
    const days = activeDays({}, 1, NOW);
    assert.deepEqual(days, calendarDays(1, NOW).map(date => ({ date, calls: 0, statuses: {} })));
    assert.deepEqual(days.map(day => day.date), ['2026-12-01', '2026-12-02']);
  });
});

describe('deltaPercent', () => {
  it('reports the change against the previous period', () => {
    assert.equal(deltaPercent(150, 100), 50);
    assert.equal(deltaPercent(50, 100), -50);
    assert.equal(deltaPercent(0, 100), -100);
  });

  it('answers null when there is no usable previous value', () => {
    assert.equal(deltaPercent(10, 0), null, 'a zero previous count has no ratio');
    assert.equal(deltaPercent(10, -5), null);
    assert.equal(deltaPercent(10, Number.NaN), null);
    assert.equal(deltaPercent(10, Number.POSITIVE_INFINITY), null);
    assert.equal(deltaPercent(10, undefined), null);
    assert.equal(deltaPercent(Number.NaN, 10), null);
    assert.equal(deltaPercent('10', 10), null);
  });
});

describe('relativeTo', () => {
  const ago = ms => relativeTo(new Date(NOW_MS - ms).toISOString(), NOW_MS);

  it('crosses the five second, minute, hour and day boundaries exactly', () => {
    assert.equal(ago(0), 'just now');
    assert.equal(ago(4_999), 'just now');
    assert.equal(ago(5_000), '5s ago');
    assert.equal(ago(59_999), '59s ago');
    assert.equal(ago(60_000), '1m ago');
    assert.equal(ago(59 * 60_000), '59m ago');
    assert.equal(ago(60 * 60_000), '1h ago');
    assert.equal(ago(23 * 3_600_000), '23h ago');
    assert.equal(ago(24 * 3_600_000), '1d ago');
    assert.equal(ago(3 * 86_400_000), '3d ago');
  });

  it('accepts a millisecond reading as well as a timestamp string', () => {
    assert.equal(relativeTo(NOW_MS - 120_000, NOW_MS), '2m ago');
  });

  it('renders an unparsable timestamp as an em dash', () => {
    assert.equal(relativeTo('not a date', NOW_MS), '—');
    assert.equal(relativeTo(null, NOW_MS), '—');
    assert.equal(relativeTo(undefined, NOW_MS), '—');
  });
});

describe('surfaceOf', () => {
  it('takes the segment before the first dot', () => {
    assert.equal(surfaceOf('webui.trace'), 'webui');
    assert.equal(surfaceOf('mcp.search'), 'mcp');
    assert.equal(surfaceOf('cli.status'), 'cli');
  });

  it('answers other for a bare name or an empty prefix', () => {
    assert.equal(surfaceOf('search'), 'other');
    assert.equal(surfaceOf('.trace'), 'other');
    assert.equal(surfaceOf(''), 'other');
  });
});

describe('statusClass', () => {
  it('classes the three named outcomes', () => {
    assert.equal(statusClass('ok'), 'ok');
    assert.equal(statusClass('not_found'), 'not_found');
    assert.equal(statusClass('error'), 'error');
  });

  it('never calls a non-error outcome an error', () => {
    for (const status of ['busy', 'nothing_to_do', 'bootstrapping', 'ambiguous', '']) {
      assert.equal(statusClass(status), 'other', `${status || '(empty)'} is not a failure`);
    }
  });
});

describe('successRate', () => {
  it('is ok over every status value', () => {
    assert.equal(successRate({ ok: 3, not_found: 1 }), 0.75);
    assert.equal(successRate({ ok: 5 }), 1);
    assert.equal(successRate({ error: 2 }), 0);
  });

  it('answers null when nothing was recorded', () => {
    assert.equal(successRate({}), null);
    assert.equal(successRate({ ok: 0 }), null);
    assert.equal(successRate(undefined), null);
  });
});

describe('functionRows', () => {
  it('reads the three statuses and the duration percentiles with zero fallbacks', () => {
    const rows = functionRows({
      functions: [
        {
          function: 'webui.trace',
          surface: 'webui',
          calls: 6,
          statuses: { ok: 4, not_found: 1, error: 1 },
          duration_ms: { p50: 12, p95: 40, mean: 18, max: 61 },
        },
        { function: 'mcp.search', surface: 'mcp', calls: 2, statuses: { ok: 2 } },
      ],
    });
    assert.deepEqual(rows, [
      { function: 'webui.trace', surface: 'webui', calls: 6, ok: 4, notFound: 1, error: 1, p50: 12, p95: 40, max: 61 },
      { function: 'mcp.search', surface: 'mcp', calls: 2, ok: 2, notFound: 0, error: 0, p50: 0, p95: 0, max: 0 },
    ]);
  });

  it('derives the surface when the summary omits it', () => {
    const [row] = functionRows({ functions: [{ function: 'cli.status', calls: 1, statuses: { ok: 1 } }] });
    assert.equal(row.surface, 'cli');
  });

  it('answers no rows for an empty summary', () => {
    assert.deepEqual(functionRows({ functions: [] }), []);
    assert.deepEqual(functionRows(undefined), []);
  });
});

const sortable = () => [
  { function: 'webui.trace', calls: 5, ok: 4, notFound: 0, error: 1, p50: 10, p95: 20, max: 30 },
  { function: 'mcp.search', calls: 5, ok: 5, notFound: 0, error: 0, p50: 5, p95: 9, max: 9 },
  { function: 'cli.status', calls: 1, ok: 1, notFound: 0, error: 0, p50: 1, p95: 1, max: 1 },
];

describe('sortFunctionRows', () => {
  it('sorts a numeric key in both directions', () => {
    assert.deepEqual(sortFunctionRows(sortable(), 'calls', 'asc').map(row => row.function), [
      'cli.status',
      'mcp.search',
      'webui.trace',
    ]);
    assert.deepEqual(sortFunctionRows(sortable(), 'p95', 'desc').map(row => row.function), [
      'webui.trace',
      'mcp.search',
      'cli.status',
    ]);
  });

  it('breaks a numeric tie by function ascending in both directions', () => {
    assert.deepEqual(sortFunctionRows(sortable(), 'calls', 'desc').map(row => row.function), [
      'mcp.search',
      'webui.trace',
      'cli.status',
    ]);
  });

  it('sorts the function key itself and returns a new array', () => {
    const rows = sortable();
    const asc = sortFunctionRows(rows, 'function', 'asc');
    assert.deepEqual(asc.map(row => row.function), ['cli.status', 'mcp.search', 'webui.trace']);
    assert.deepEqual(sortFunctionRows(rows, 'function', 'desc').map(row => row.function), [
      'webui.trace',
      'mcp.search',
      'cli.status',
    ]);
    assert.notEqual(asc, rows);
    assert.deepEqual(rows.map(row => row.function), ['webui.trace', 'mcp.search', 'cli.status'], 'input untouched');
  });
});

describe('functionSurfaceCounts and filterFunctionRows', () => {
  // One row per offered split, one bare name whose surface is `other`, and one carrying a surface the
  // page has no chip for: `other` has to collect both, or the chips would not add up to All.
  const rows = [
    { function: 'webui.trace', surface: 'webui', calls: 60 },
    { function: 'cli.status', surface: 'cli', calls: 7 },
    { function: 'mcp.search', surface: 'mcp', calls: 5 },
    { function: 'search', surface: 'other', calls: 2 },
    { function: 'worker.index', surface: 'worker', calls: 1 },
  ];

  it('counts functions per surface and puts an unknown prefix under other', () => {
    assert.deepEqual(functionSurfaceCounts(rows), { all: 5, webui: 1, mcp: 1, cli: 1, other: 2 });
    assert.deepEqual(functionSurfaceCounts([]), { all: 0, webui: 0, mcp: 0, cli: 0, other: 0 });
    assert.deepEqual(functionSurfaceCounts(undefined), { all: 0, webui: 0, mcp: 0, cli: 0, other: 0 });
  });

  it('counts by the function name when a row carries no surface', () => {
    const nameless = [{ function: 'webui.status' }, { function: 'cli.trace' }, { function: 'bare' }];
    assert.deepEqual(functionSurfaceCounts(nameless), { all: 3, webui: 1, mcp: 0, cli: 1, other: 1 });
  });

  it('narrows to one surface and leaves the rows it was given untouched', () => {
    assert.deepEqual(filterFunctionRows(rows, 'webui').map(row => row.function), ['webui.trace']);
    assert.deepEqual(filterFunctionRows(rows, 'cli').map(row => row.function), ['cli.status']);
    assert.deepEqual(filterFunctionRows(rows, 'other').map(row => row.function), ['search', 'worker.index']);
    assert.equal(filterFunctionRows(rows, 'mcp').length, 1);
    assert.equal(rows.length, 5, 'input untouched');
  });

  it('answers every row for all, and a new array that can be sorted in place', () => {
    const all = filterFunctionRows(rows, 'all');
    assert.equal(all.length, 5);
    assert.notEqual(all, rows);
    assert.equal(filterFunctionRows(rows, undefined).length, 5);
    assert.deepEqual(filterFunctionRows([], 'webui'), []);
    assert.deepEqual(filterFunctionRows(undefined, 'webui'), []);
  });

  it('reports a surface nothing matches as an empty table rather than every row', () => {
    const webuiOnly = [{ function: 'webui.trace', surface: 'webui' }];
    assert.deepEqual(filterFunctionRows(webuiOnly, 'cli'), []);
    assert.deepEqual(functionSurfaceCounts(webuiOnly), { all: 1, webui: 1, mcp: 0, cli: 0, other: 0 });
  });
});

describe('eventCounts', () => {
  const executions = [
    { function: 'mcp.search', status: 'ok' },
    { function: 'mcp.trace', status: 'busy' },
    { function: 'webui.trace', status: 'ok' },
    { function: 'cli.status', status: 'error' },
    { function: 'search', status: 'ok' },
  ];

  it('counts every non-ok status as a problem, busy included', () => {
    assert.deepEqual(eventCounts(executions), { all: 5, problems: 2, mcp: 2, webui: 1, cli: 1 });
  });

  it('answers zeroes for rows that are not an array', () => {
    assert.deepEqual(eventCounts(undefined), { all: 0, problems: 0, mcp: 0, webui: 0, cli: 0 });
  });
});

describe('filterExecutions', () => {
  // `args` is the recorded argument-name list the server sends, never the values.
  const executions = [
    { function: 'mcp.search', status: 'ok', args: ['query', 'kind'] },
    { function: 'mcp.trace', status: 'busy', args: ['symbol'] },
    { function: 'webui.trace', status: 'error', args: ['name'] },
  ];

  it('filters by surface and by status grouping', () => {
    assert.equal(filterExecutions(executions, 'all', '').length, 3);
    assert.deepEqual(filterExecutions(executions, 'problems', '').map(row => row.function), ['mcp.trace', 'webui.trace']);
    assert.deepEqual(filterExecutions(executions, 'mcp', '').map(row => row.function), ['mcp.search', 'mcp.trace']);
    assert.deepEqual(filterExecutions(executions, 'webui', '').map(row => row.function), ['webui.trace']);
    assert.deepEqual(filterExecutions(executions, 'cli', ''), []);
  });

  it('matches the needle against the function name or an argument name, case-insensitively', () => {
    assert.deepEqual(filterExecutions(executions, 'all', 'TRACE').map(row => row.function), ['mcp.trace', 'webui.trace']);
    assert.deepEqual(filterExecutions(executions, 'all', 'symbol').map(row => row.function), ['mcp.trace']);
    assert.deepEqual(filterExecutions(executions, 'problems', 'nam').map(row => row.function), ['webui.trace']);
  });

  it('treats an empty or blank needle as matching everything the filter allows', () => {
    assert.equal(filterExecutions(executions, 'all', '').length, 3);
    assert.equal(filterExecutions(executions, 'all', '   ').length, 3);
    assert.equal(filterExecutions(executions, 'all', undefined).length, 3);
    assert.equal(filterExecutions(executions, 'problems', '  ').length, 2);
  });

  it('answers no rows for an empty list', () => {
    assert.deepEqual(filterExecutions(undefined, 'all', ''), []);
  });
});
