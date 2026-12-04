import { expect, test } from './fixtures.js';

const HOSTILE = '<img src=x onerror="window.__pwned=1">';
const SEVEN_TOOLS = ['status', 'trace', 'summary', 'search', 'impact', 'expand', 'index'];
const MAIN_QN = 'src/main.rs::helper';

// Records requests, API error responses, and page failures for one test.
function observe(page) {
  const seen = { requests: [], problems: [], apiErrors: [], resourceErrors: 0, pending: [], navigations: 0 };
  page.on('request', request => seen.requests.push(request.url()));
  page.on('dialog', dialog => seen.problems.push(`dialog: ${dialog.message()}`));
  page.on('pageerror', error => seen.problems.push(`pageerror: ${error.message}`));
  page.on('console', message => {
    if (message.type() !== 'error') return;
    // A browser may still ask for /favicon.ico; index.html declares the Sangkar mark instead.
    if (message.location().url.endsWith('/favicon.ico')) return;
    if (message.text().startsWith('Failed to load resource')) seen.resourceErrors += 1;
    else seen.problems.push(`console error: ${message.text()}`);
  });
  page.on('response', response => {
    if (!response.url().includes('/webui/api/') || response.status() < 400) return;
    seen.pending.push(
      response.json().then(
        body => seen.apiErrors.push({ status: response.status(), code: body?.error?.code, url: response.url() }),
        () => seen.apiErrors.push({ status: response.status(), code: null, url: response.url() }),
      ),
    );
  });
  page.on('framenavigated', frame => {
    if (frame === page.mainFrame()) seen.navigations += 1;
  });
  return seen;
}

// Clean means: no page errors or dialogs, and every failed resource load is an expected not_indexed 409 API answer.
async function assertClean(seen) {
  await Promise.all(seen.pending);
  const unexpected = seen.apiErrors.filter(error => !(error.status === 409 && error.code === 'not_indexed'));
  expect(unexpected, `unexpected API errors: ${JSON.stringify(unexpected)}`).toEqual([]);
  expect(seen.resourceErrors, 'failed resource loads without a matching API error').toBe(seen.apiErrors.length);
  expect(seen.problems).toEqual([]);
}

async function openSangkar(page, origin, repo) {
  await page.goto(`${origin}/#sangkar`);
  await page.locator('#project-select').selectOption(repo.id);
  await expect(page.locator('#project-root')).toHaveText(repo.root);
  await expect(page.getByRole('heading', { name: 'Sangkar', exact: true })).toBeVisible();
}

async function runTool(page, name) {
  await page.locator('#tool-select').selectOption(name);
  await page.getByRole('button', { name: `Run ${name}`, exact: true }).click();
}

test('routing: every request is same-origin under /webui/api and the document is served by the daemon', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await expect(page.locator('button[aria-label="src/main.rs"]')).toBeVisible();
  await page.locator('#tool-select').selectOption('search');
  await page.locator('#tool-field-query').fill('helper');
  await page.getByRole('button', { name: 'Run search', exact: true }).click();
  await expect(page.getByText("Found 1 declaration for 'helper'")).toBeVisible();

  const offOrigin = seen.requests.filter(url => !url.startsWith(`${daemon.origin}/`));
  expect(offOrigin, `off-origin requests (CDN, font, remote API): ${offOrigin.join(', ')}`).toEqual([]);
  const outsidePrefix = seen.requests.filter(url => {
    const path = new URL(url).pathname;
    return !(path === '/' || path.startsWith('/webui/api/') || path.startsWith('/assets/') || path === '/favicon.ico');
  });
  expect(outsidePrefix, `same-origin requests outside /webui/api: ${outsidePrefix.join(', ')}`).toEqual([]);
  expect(seen.requests.some(url => url.startsWith(`${daemon.origin}/webui/api/`))).toBe(true);
  await assertClean(seen);

  // Browser-origin proof: the page's host:port is the daemon URL the fixture read from `daemon status --json`.
  expect(await page.evaluate(() => location.host)).toBe(new URL(daemon.origin).host);
});

test('live append: a telemetry record written to the project appears without reload', async ({ page, daemon }) => {
  const seen = observe(page);
  await page.goto(`${daemon.origin}/`);
  await page.getByRole('link', { name: 'Telemetry', exact: true }).click();
  await page.locator('#project-select').selectOption(daemon.repos.a.id);
  await expect(page.getByRole('heading', { name: 'Execution events', exact: true })).toBeVisible();
  const navigationsBefore = seen.navigations;

  await daemon.appendTelemetry('a', { function: 'live-append-probe' });

  // Telemetry polls every 5s; allow two poll intervals.
  await expect(page.getByRole('cell', { name: 'live-append-probe', exact: true })).toBeVisible({ timeout: 15_000 });
  expect(seen.navigations, 'page navigated (reloaded) during live append').toBe(navigationsBefore);
  await assertClean(seen);
});

test('selector isolation: switching project shows only that project content', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await expect(page.locator('button[aria-label="src/main.rs"]')).toBeVisible();
  await expect(page.locator('button[aria-label="src/lib.rs"]')).toHaveCount(0);

  await page.locator('#project-select').selectOption(daemon.repos.b.id);
  await expect(page.locator('#project-root')).toHaveText(daemon.repos.b.root);
  await expect(page.locator('button[aria-label="src/lib.rs"]')).toBeVisible();
  await expect(page.locator('button[aria-label="src/main.rs"]')).toHaveCount(0);
  await assertClean(seen);
});

test('empty index: a registered repo with no published graph shows the empty state, not an error', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.c);
  await expect(page.getByRole('status').filter({ hasText: 'No published index for this project' }).first()).toBeVisible();
  // main.jsx always renders an empty role=alert; only a non-empty one is an error.
  await expect(page.getByRole('alert').filter({ hasText: /\S/ })).toHaveCount(0);
  await assertClean(seen);
});

test('tree: indexed files and symbols render for the project', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await page.locator('button[aria-label="src/main.rs"]').click();
  await expect(page.locator('button[title="src/main.rs::run"]')).toBeVisible();
  await expect(page.locator('button[title="src/main.rs::helper"]')).toBeVisible();
  await assertClean(seen);
});

test('tree: automatically loads every file page and filters the full list', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const cursors = [];
  await page.route(`**/projects/${a.id}/tree**`, route => {
    const query = new URL(route.request().url()).searchParams;
    if (query.has('file')) return route.continue();
    const after = query.get('after');
    cursors.push(after);
    const entries = after === 'page-2' ? [{ path: 'z-last/target.rs', language: 'rust' }]
      : Array.from({ length: 100 }, (_, i) => ({ path: `src/file-${i}.rs`, language: 'rust' }));
    return route.fulfill({ json: { entries, generation: 'test-gen', next: after ? null : 'page-2' } });
  });
  await openSangkar(page, daemon.origin, a);
  const file = page.getByRole('button', { name: 'z-last/target.rs', exact: true });
  await expect(file).toBeVisible();
  expect(cursors).toEqual([null, 'page-2']);
  await expect(page.getByRole('button', { name: 'Load more files' })).toHaveCount(0);
  await page.getByRole('searchbox', { name: 'Filter indexed files' }).fill('target.rs');
  await expect(file).toBeVisible();
  await expect(page.getByText('1 of 101 indexed files shown.')).toBeVisible();
});

test('tree: file and symbol panes stay equal with independent scrolling', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  await page.route(`**/projects/${a.id}/tree**`, route => {
    const isOutline = new URL(route.request().url()).searchParams.has('file');
    const entries = isOutline
      ? Array.from({ length: 60 }, (_, i) => ({ id: i + 1, qn: `src/main.rs::f${i}`, name: `f${i}`, kind: 'function', line: i + 1 }))
      : [{ path: 'src/main.rs', language: 'rust' }, ...Array.from({ length: 59 }, (_, i) => ({ path: `src/page-${i}.rs`, language: 'rust' }))];
    return route.fulfill({ json: { entries, generation: 'test-gen', next: null } });
  });
  await page.setViewportSize({ width: 1600, height: 900 });
  await openSangkar(page, daemon.origin, a);
  const explorer = page.getByRole('region', { name: 'Explorer', exact: true });
  const symbols = page.getByRole('region', { name: /^Symbols/ });
  const paneHeights = async () => [(await explorer.boundingBox()).height, (await symbols.boundingBox()).height];
  const before = await paneHeights();
  expect(Math.abs(before[0] - before[1])).toBeLessThanOrEqual(1);
  await page.getByRole('button', { name: 'src/main.rs', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Symbols in src/main.rs' })).toBeVisible();
  const files = page.getByLabel('Indexed files', { exact: true });
  const outline = page.getByLabel('Symbols', { exact: true });
  for (const viewport of [{ width: 1600, height: 900 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(viewport);
    await expect(outline.getByRole('button', { name: /f59/ })).toBeVisible();
    const [fileHeight, symbolHeight] = await paneHeights();
    expect(Math.abs(fileHeight - symbolHeight)).toBeLessThanOrEqual(1);
    if (viewport.width === 1600) expect([fileHeight, symbolHeight]).toEqual(before);
    expect(await files.evaluate(el => el.scrollHeight - el.clientHeight)).toBeGreaterThan(0);
    expect(await outline.evaluate(el => el.scrollHeight - el.clientHeight)).toBeGreaterThan(0);
    await outline.evaluate(el => { el.scrollTop = el.scrollHeight; });
    expect(await outline.evaluate(el => el.scrollTop)).toBeGreaterThan(0);
    expect(await files.evaluate(el => el.scrollTop)).toBe(0);
  }
});

test('workspace: fixed desktop panels leave the full center body for the project canvas', async ({ page, daemon }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await openSangkar(page, daemon.origin, daemon.repos.a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  await expect(overview.getByRole('application', { name: 'Project graph canvas' })).toBeVisible();
  await expect(overview.getByLabel('Graph status')).toContainText('Coverage:');
  await expect(overview.getByRole('list', { name: 'Node types' })).toBeVisible();

  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  await expect(page.getByRole('button', { name: 'Analyze file impact' })).toBeInViewport();
  await page.locator('#tool-select').selectOption('expand');

  const layout = await page.evaluate(() => {
    const measure = slot => {
      const el = document.querySelector(`[data-slot="${slot}"]`);
      const { x, y, width, height, bottom } = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      return { x, y, width, height, bottom, overflow: style.overflowY, scroll: el.scrollHeight - el.clientHeight };
    };
    const body = document.querySelector('[data-slot="graph-body"]');
    const style = getComputedStyle(body);
    return {
      documentHeight: document.documentElement.scrollHeight, viewportHeight: window.innerHeight,
      workspace: measure('base-panel'), left: measure('left-panel'), center: measure('main-panel'), right: measure('right-panel'),
      files: measure('file-explorer'), symbols: measure('symbols-explorer'), workbench: measure('tool-console'),
      relationships: measure('node-relationships'), body: measure('graph-body'), canvas: measure('project-canvas'),
      bodyInsets: [style.padding, style.margin, style.borderWidth],
    };
  });
  const { workspace, left, center, right, files, symbols, workbench, relationships, body, canvas } = layout;
  expect(layout.documentHeight).toBe(layout.viewportHeight);
  expect(workspace.bottom).toBe(layout.viewportHeight);
  for (const panel of [left, center, right]) expect(panel.height).toBe(workspace.height);
  expect(left.width).toBeCloseTo(workspace.width * 0.2);
  expect(center.width).toBeCloseTo(workspace.width * 0.6);
  expect(right.width).toBeCloseTo(workspace.width * 0.2);
  for (const pane of [files, symbols, workbench, relationships]) expect(pane.height).toBeCloseTo(workspace.height / 2);
  expect(workbench.overflow).toBe('auto');
  expect(workbench.scroll).toBeGreaterThan(0);
  expect(relationships.overflow).toBe('clip');
  expect(layout.bodyInsets).toEqual(['0px', '0px', '0px']);
  expect([canvas.x, canvas.y, canvas.width, canvas.height]).toEqual([body.x, body.y, body.width, body.height]);
});

test('graph: project overview opens one-hop details by keyboard without hiding the overview', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  await expect(overview.getByText(/^[1-9]\d* nodes · [1-9]\d* edges$/)).toBeVisible();
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(canvas).toBeVisible();
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toHaveCount(0);
  expect(seen.requests.filter(url => url.endsWith('/tools/trace'))).toEqual([]);

  // Wait for the projection and one painted frame, or the first arrow press lands on an empty node list
  // and is swallowed.
  await expect.poll(() => seen.requests.filter(url => url.includes('/graph/projection')).length).toBeGreaterThan(0);
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));

  // With keyboard focus, arrows traverse circles in layout order and Enter opens the node. The worker
  // computes that order, so the bound is larger than the node count: every node is visited at most once.
  await canvas.focus();
  for (let i = 0; i < 16 && !(await overview.getByText('function: src/main.rs::helper', { exact: true }).count()); i++) {
    await canvas.press('ArrowRight');
  }
  await expect(overview.getByText('function: src/main.rs::helper', { exact: true })).toBeVisible();
  await canvas.press('Enter');
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Open src/main.rs::run', exact: true })).toBeVisible();
  await expect(canvas).toBeVisible();
  await page.getByRole('button', { name: 'Clear focus', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toHaveCount(0);
  await expect(canvas).toBeVisible();
  await assertClean(seen);
});

const GENERATION = 'test-generation';
const FILE_NODE = { id: '1', kind: 'file', name: 'main.rs', qn: 'src/main.rs::main.rs', path: 'src/main.rs', start_line: null, end_line: null, x: -100, y: 0, degree: 1 };
const FN_NODE = { id: '2', kind: 'function', name: 'helper', qn: MAIN_QN, path: 'src/main.rs', start_line: 4, end_line: 4, x: 100, y: 0, degree: 1 };
const CALL_EDGE = { source: '2', target: '1', kind: 'calls', weight: 1 };

const projectionOf = (nodes, edges) => ({ generation: GENERATION, nodes, edges, nodes_truncated: false, edges_truncated: false });

// Mocks the canonical graph routes. The projection answers with the whole published graph and its laid-out
// coordinates; stats reports its bounds, as the server does. Filtering happens in the browser, so the
// projection is the only graph request the canvas makes.
async function mockGraph(page, repo, { stats, projection, neighbors } = {}) {
  const calls = { stats: 0, projection: [], neighbors: [] };
  await page.route(`**/projects/${repo.id}/graph/stats`, route => {
    calls.stats += 1;
    return route.fulfill({ json: stats ?? { total_nodes: 2, total_edges: 1, bounds: { min_x: -100, max_x: 100, min_y: 0, max_y: 0 }, generation: GENERATION } });
  });
  await page.route(`**/projects/${repo.id}/graph/projection`, route => {
    calls.projection.push(new URL(route.request().url()).pathname);
    if (projection) return projection(route);
    return route.fulfill({ json: projectionOf([FILE_NODE, FN_NODE], [CALL_EDGE]) });
  });
  await page.route(`**/projects/${repo.id}/graph/node/*/neighbors`, route => {
    const id = route.request().url().split('/node/')[1].split('/')[0];
    calls.neighbors.push(id);
    if (neighbors) return neighbors(route, id);
    return route.fulfill({ json: { generation: GENERATION, node: FN_NODE, incoming: [{ node: FILE_NODE, kind: 'contains', weight: 1 }], outgoing: [] } });
  });
  return calls;
}

test('graph: stats initialise the canvas and the projection is fetched once', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a);
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(overview.getByText('2 nodes · 1 edges', { exact: true })).toBeVisible();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  expect(calls.projection).toEqual([`/webui/api/projects/${a.id}/graph/projection`]);

  // The canvas holds the whole projection, so a wheel notch zooms client-side and asks for nothing.
  const { width, height } = await canvas.boundingBox();
  await canvas.hover({ position: { x: width / 2, y: height / 2 } });
  await page.mouse.wheel(0, -600);
  await page.waitForTimeout(400);
  expect(calls.projection).toHaveLength(1);
  expect(calls.stats).toBe(1);
  expect(await canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('grab');
});

test('graph: empty bounds render the empty state without a projection request', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a, { stats: { total_nodes: 0, total_edges: 0, bounds: null, generation: GENERATION } });
  await openSangkar(page, daemon.origin, a);
  await expect(page.getByRole('region', { name: 'Project graph' }).getByRole('status').filter({ hasText: 'No nodes in the published graph.' })).toBeVisible();
  expect(calls.projection).toEqual([]);
});

test('graph: a projection from a different generation is discarded and the graph reloads stats', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  let served = 0;
  const calls = await mockGraph(page, a, {
    projection: route => {
      served += 1;
      const generation = served === 1 ? 'other-generation' : GENERATION;
      return route.fulfill({ json: { ...projectionOf([FILE_NODE], []), generation } });
    },
  });
  await openSangkar(page, daemon.origin, a);
  await expect(page.getByRole('region', { name: 'Project graph' }).getByRole('alert')).toContainText('Graph changed while loading');
  expect(calls.stats).toBe(1);
});

test('graph: a click on a node inspects its one-hop neighbours and cancels the stale request', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  // One node and no edges: the layout keeps the published place and the fit centres it, so the click lands
  // on the circle whether or not the worker has answered yet.
  const calls = await mockGraph(page, a, { projection: route => route.fulfill({ json: projectionOf([FN_NODE], []) }) });
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(canvas).toBeVisible();
  // A node with no selected relation is hidden by default; keep it so there is a circle to click.
  await overview.getByRole('checkbox', { name: 'Hide disconnected nodes' }).uncheck();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const { width, height } = await canvas.boundingBox();
  await canvas.click({ position: { x: width / 2, y: height / 2 } });
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
  expect(calls.neighbors).toEqual(['2']);
  await expect(overview.getByText(/1 in, 0 out/)).toBeVisible();
});

test('graph: a click on a node opens its file and marks the same symbol in the Symbols pane', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  // The mock carries the real node id, so the tree row the graph selects is the one it must mark.
  const tree = await page.request.get(`${daemon.origin}/webui/api/projects/${a.id}/tree?file=src%2Fmain.rs`).then(response => response.json());
  const helper = tree.entries.find(entry => entry.qn === MAIN_QN);
  expect(helper).toBeTruthy();
  const node = { ...FN_NODE, id: String(helper.id) };
  const calls = await mockGraph(page, a, { projection: route => route.fulfill({ json: projectionOf([node], []) }) });
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(canvas).toBeVisible();
  // The only node has no relation, so it is hidden by default; keep it, then the fit centres it alone.
  await overview.getByRole('checkbox', { name: 'Hide disconnected nodes' }).uncheck();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const { width, height } = await canvas.boundingBox();
  await canvas.click({ position: { x: width / 2, y: height / 2 } });

  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
  const symbols = page.getByRole('region', { name: 'Symbols in src/main.rs' });
  await expect(symbols).toBeVisible();
  await expect(symbols.locator('button[title="src/main.rs::helper"]')).toHaveAttribute('aria-current', 'true');
  await expect(symbols.locator('button[title="src/main.rs::run"]')).not.toHaveAttribute('aria-current', 'true');
});

test('graph: a projection whose symbols share no relation hides the isolated nodes and says why', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  await mockGraph(page, a, {
    stats: { total_nodes: 2, total_edges: 0, bounds: { min_x: -100, max_x: 100, min_y: 0, max_y: 0 }, generation: GENERATION },
    projection: route => route.fulfill({ json: projectionOf([FILE_NODE, FN_NODE], []) }),
  });
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });

  // Defaults hide disconnected nodes, so an edge-free projection has nothing to draw at all.
  await expect(overview.getByText('0 nodes · 0 edges', { exact: true })).toBeVisible();
  await expect(overview.getByText('No nodes match this filter. Enable disconnected nodes to see all 2.', { exact: true })).toBeVisible();

  // Keeping them draws both circles and says the selected relations connect none of them.
  await overview.getByRole('checkbox', { name: 'Hide disconnected nodes' }).uncheck();
  await expect(overview.getByText('2 nodes · 0 edges', { exact: true })).toBeVisible();
  await expect(overview.getByText('The active nodes share no selected relation.', { exact: true })).toBeVisible();
  const { width, height } = await canvas.boundingBox();
  await canvas.hover({ position: { x: width - 24, y: height / 2 } });
  await expect.poll(() => canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('pointer');
});

test('tree: a graph selection opens its file once and the Explorer stays on the file browsed next', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a);
  await openSangkar(page, daemon.origin, a);
  const canvas = page.getByRole('region', { name: 'Project graph' }).getByRole('application', { name: 'Project graph canvas' });
  await expect(canvas).toBeVisible();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const { width, height } = await canvas.boundingBox();
  await canvas.click({ position: { x: width - 24, y: height / 2 } });
  await expect(page.locator('#index-symbols-title')).toHaveText('Symbols in src/main.rs');

  // Following the selection must not pin the pane: a different file stays open and lists its own symbols.
  await page.locator('button[aria-label="src/extra.rs"]').click();
  await expect(page.locator('#index-symbols-title')).toHaveText('Symbols in src/extra.rs');
  await expect(page.locator('button[title="src/extra.rs::spare"]')).toBeVisible();
});

test('graph: the wheel zooms around the pointer without refetching the projection', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a);
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(overview.getByText('2 nodes · 1 edges', { exact: true })).toBeVisible();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const { width, height } = await canvas.boundingBox();

  // One of the two nodes sits 24 px from the right edge at the fit zoom; one strong notch around the centre
  // pushes it off the canvas, so the same point stops being a node. Nothing was fetched in between.
  await canvas.hover({ position: { x: width - 24, y: height / 2 } });
  await expect.poll(() => canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('pointer');
  await canvas.hover({ position: { x: width / 2, y: height / 2 } });
  await page.mouse.wheel(0, -600);
  await canvas.hover({ position: { x: width - 24, y: height / 2 } });
  await expect.poll(() => canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('grab');
  expect(calls.projection).toHaveLength(1);
});

test('graph: the pointer becomes a hand over a node', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a);
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const { width, height } = await canvas.boundingBox();

  // One node sits on the right edge of the fit bounds, 24 px from the canvas edge, whatever the worker's
  // layout puts there.
  await canvas.hover({ position: { x: width - 24, y: height / 2 } });
  await expect.poll(() => canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('pointer');

  // The canvas centre is empty world space: panning, not a node.
  await canvas.hover({ position: { x: width / 2 + 40, y: height / 2 + 40 } });
  await expect.poll(() => canvas.evaluate(node => getComputedStyle(node).cursor)).toBe('grab');
});

test('graph: selecting a symbol in the Explorer focuses its node without a second projection', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a);
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  const fetched = calls.projection.length;

  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator('button[title="src/main.rs::helper"]').click();

  // The selection loads the node's neighbours and recentres the camera on it; the camera move is client-side,
  // so the projection is still the one request the canvas made.
  await expect.poll(() => calls.neighbors.length).toBeGreaterThan(0);
  expect(calls.neighbors).toHaveLength(1);
  await expect(overview.locator('#project-graph-help')).toContainText(`function: ${MAIN_QN}`);
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
  expect(calls.projection).toHaveLength(fetched);
  await expect(canvas).toBeVisible();
});

test('graph: a neighbours response from a different generation is ignored', async ({ page, daemon }) => {
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a, {
    stats: { total_nodes: 1, total_edges: 0, bounds: { min_x: 100, max_x: 100, min_y: 0, max_y: 0 }, generation: GENERATION },
    projection: route => route.fulfill({ json: projectionOf([FN_NODE], []) }),
    neighbors: route => route.fulfill({ json: { generation: 'other', node: FN_NODE, incoming: [], outgoing: [] } }),
  });
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });
  const canvas = overview.getByRole('application', { name: 'Project graph canvas' });
  await expect(canvas).toBeVisible();
  // Nodes arrive with the projection; keep the relation-free node, then wait before clicking.
  await overview.getByRole('checkbox', { name: 'Hide disconnected nodes' }).uncheck();
  await expect.poll(() => calls.projection.length).toBeGreaterThan(0);
  await expect(overview.getByText('1 nodes · 0 edges', { exact: true })).toBeVisible();
  const { width, height } = await canvas.boundingBox();
  await canvas.click({ position: { x: width / 2, y: height / 2 } });
  await expect(overview.getByRole('alert')).toContainText('Graph changed while loading');
  expect(calls.neighbors).toEqual(['2']);
});

// A file containing two functions that call each other, plus a symbol reachable only by an import.
const PIPELINE_NODES = [
  { id: '10', kind: 'file', name: 'main.rs', qn: 'src/main.rs::main.rs', path: 'src/main.rs', start_line: null, end_line: null, x: 0, y: 0, degree: 3 },
  { id: '11', kind: 'function', name: 'run', qn: 'src/main.rs::run', path: 'src/main.rs', start_line: 1, end_line: 3, x: 100, y: 100, degree: 2 },
  { id: '12', kind: 'function', name: 'helper', qn: MAIN_QN, path: 'src/main.rs', start_line: 4, end_line: 4, x: 200, y: 100, degree: 2 },
  { id: '20', kind: 'module', name: 'ext', qn: 'src/ext.rs::ext', path: 'src/ext.rs', start_line: null, end_line: null, x: 300, y: 0, degree: 1 },
];
const PIPELINE_EDGES = [
  { source: '10', target: '11', kind: 'contains', weight: 1 },
  { source: '10', target: '12', kind: 'contains', weight: 1 },
  { source: '11', target: '12', kind: 'calls', weight: 1 },
  { source: '20', target: '10', kind: 'imports', weight: 1 },
];

test('graph: every filter change re-extracts and re-lays out the subgraph', async ({ page, daemon }) => {
  const seen = observe(page);
  const { a } = daemon.repos;
  const calls = await mockGraph(page, a, {
    stats: { total_nodes: 4, total_edges: 4, bounds: { min_x: 0, max_x: 300, min_y: 0, max_y: 100 }, generation: GENERATION },
    projection: route => route.fulfill({ json: projectionOf(PIPELINE_NODES, PIPELINE_EDGES) }),
  });
  await openSangkar(page, daemon.origin, a);
  const overview = page.getByRole('region', { name: 'Project graph' });

  // Defaults: All Relations with disconnected nodes hidden keeps the whole published graph.
  await expect(overview.getByText('4 nodes · 4 edges', { exact: true })).toBeVisible();
  await expect(overview.getByText('Showing 4 of 4 nodes · 4 of 4 edges', { exact: true })).toBeVisible();
  await expect.poll(() => calls.projection.length).toBe(1);

  // Execution Flow keeps only the call, so the file and the import-only symbol leave the layout.
  await overview.getByRole('button', { name: 'Execution Flow', exact: true }).click();
  await expect(overview.getByRole('button', { name: 'Execution Flow', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(overview.getByText('2 nodes · 1 edges', { exact: true })).toBeVisible();
  await expect(overview.getByText('Showing 2 of 4 nodes · 1 of 4 edges', { exact: true })).toBeVisible();

  // Keeping disconnected nodes brings them back without their unselected lines.
  await overview.getByRole('checkbox', { name: 'Hide disconnected nodes' }).uncheck();
  await expect(overview.getByText('4 nodes · 1 edges', { exact: true })).toBeVisible();

  await overview.getByRole('button', { name: 'All Relations', exact: true }).click();
  await expect(overview.getByText('4 nodes · 4 edges', { exact: true })).toBeVisible();
  await expect(overview.getByText('Showing 4 of 4 nodes · 4 of 4 edges', { exact: true })).toBeVisible();
  await assertClean(seen);
});

test('graph: one-hop relationships render, switch views, and navigate to a neighbor', async ({ page, daemon }) => {
  const seen = observe(page);
  await page.goto(`${daemon.origin}/`);
  await page.locator('#project-select').selectOption(daemon.repos.a.id);
  await expect(page.getByRole('heading', { name: 'Explorer', exact: true })).toBeVisible();
  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  // Real trace output: run calls helper, and the module contains helper: 2 incoming, 0 outgoing.
  await expect(page.getByRole('img', { name: `2 incoming and 0 outgoing neighbours of ${MAIN_QN}` })).toBeVisible();
  await page.getByRole('button', { name: 'Structured List' }).click();
  await expect(page.getByRole('list', { name: 'Relationships' })).toContainText('src/main.rs::run');
  await page.getByRole('button', { name: '1-Hop Visual Graph' }).click();
  await page.getByRole('button', { name: 'Open src/main.rs::run', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'run', exact: true })).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await assertClean(seen);
});

test('graph row pages and cursors keep later relationships accessible without scrolling', async ({ page, daemon }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  const cursors = [];
  await page.route('**/tools/trace', async route => {
    const { cursor } = route.request().postDataJSON();
    cursors.push(cursor);
    const input = { ...route.request().postDataJSON() };
    delete input.cursor;
    const upstream = await route.fetch({ postData: input });
    const answer = await upstream.json();
    const { envelope } = answer;
    const [first, ...remaining] = envelope.payload.in;
    const items = [first.items[0], ...['local_second', 'local_third'].map(name => ({
      ...first.items[0], qn: `src/main.rs::${name}`,
    }))];
    envelope.payload.in = cursor ? remaining : [{ ...first, items }];
    envelope.truncated = !cursor;
    envelope.next = cursor ? null : 'trace-page-2';
    await route.fulfill({ response: upstream, json: answer });
  });
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  await page.getByRole('button', { name: 'Structured List' }).click();
  const list = page.getByRole('list', { name: 'Relationships' });
  await expect(list.getByRole('listitem')).toHaveCount(2);
  const first = list.getByRole('button', { name: 'src/main.rs::run', exact: true });
  await expect(first).toBeInViewport();
  await page.getByRole('button', { name: 'Next rows' }).click();
  await expect(list.getByRole('button', { name: 'src/main.rs::local_third', exact: true })).toBeInViewport();
  await page.getByRole('button', { name: 'Previous rows' }).click();
  await expect(first).toBeInViewport();
  await page.getByRole('button', { name: 'Next relationships' }).click();
  await expect(list.getByRole('listitem')).toHaveCount(1);
  await expect(first).toHaveCount(0);
  await page.getByRole('button', { name: 'First page' }).click();
  await expect(first).toBeInViewport();
  expect(cursors).toEqual([undefined, 'trace-page-2', undefined]);
});

test('graph impact action primes the file without running the impact tool', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  await page.getByRole('button', { name: 'Analyze file impact' }).click();
  await expect(page.locator('#tool-select')).toHaveValue('impact');
  await expect(page.locator('#tool-field-paths')).toHaveValue('src/main.rs');
  expect(seen.requests.filter(url => url.endsWith('/tools/impact'))).toEqual([]);
  await assertClean(seen);
});

test('search and summary: a search returns rows and the envelope summary renders', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await runTool(page, 'search');
  await page.locator('#tool-field-query').fill('helper');
  await page.getByRole('button', { name: 'Run search', exact: true }).click();
  await expect(page.getByText("Found 1 declaration for 'helper'")).toBeVisible();
  await expect(page.locator('pre').filter({ hasText: MAIN_QN })).toBeVisible();

  await runTool(page, 'summary');
  await expect(page.getByText('Status:')).toBeVisible();
  await assertClean(seen);
});

test('output toggles between the payload as JSON and as TOON without re-running the tool', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await runTool(page, 'search');
  await page.locator('#tool-field-query').fill('helper');
  await page.getByRole('button', { name: 'Run search', exact: true }).click();
  const output = page.locator('[data-slot="tool-console"] pre').last();
  await expect(output).toContainText(`{\n  "`);
  const json = await output.textContent();

  await page.getByRole('button', { name: 'TOON', exact: true }).click();
  await expect(page.getByRole('button', { name: 'TOON', exact: true })).toHaveAttribute('aria-pressed', 'true');
  const toon = await output.textContent();
  expect(toon).not.toBe(json);
  expect(toon).not.toContain('\n  "');
  expect(toon).toMatch(/^[a-z_]+: /m);
  expect(seen.requests.filter(url => url.endsWith('/tools/search'))).toHaveLength(1);

  await page.getByRole('button', { name: 'JSON', exact: true }).click();
  await expect(output).toHaveText(json ?? '');
  await assertClean(seen);
});

test('index confirmed: Confirm runs tools/index and shows the result', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.c);
  await runTool(page, 'index');
  await expect(page.getByRole('alert').filter({ hasText: 'Index this registered project?' })).toBeVisible();
  await expect(page.getByText(`Root: ${daemon.repos.c.root}`)).toBeVisible();

  const response = page.waitForResponse(res => res.url().endsWith('/tools/index') && res.request().method() === 'POST');
  await page.getByRole('button', { name: 'Confirm index', exact: true }).click();
  const body = await (await response).json();
  expect(body.envelope.status).toBe('ok');
  await expect(page.getByText('Status:')).toBeVisible();
  await assertClean(seen);
});

test('index locked: the graph stays open when a writer already holds the lock', async ({ page, daemon }) => {
  await page.route('**/tools/index', route => route.fulfill({ json: {
    envelope: {
      status: 'error', summary: 'Index is locked.', error: { code: 'index_locked', message: 'Another writer holds the lock.' },
    },
    toon: 'status: error',
  } }));
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
  await runTool(page, 'index');
  await page.getByRole('button', { name: 'Confirm index', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: /^Index locked/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'helper', exact: true })).toBeVisible();
});

test('index cancelled: Cancel sends no tools/index request', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.c);
  await runTool(page, 'index');
  await expect(page.getByRole('alert').filter({ hasText: 'Index this registered project?' })).toBeVisible();
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'Index this registered project?' })).toHaveCount(0);
  await page.waitForTimeout(500);
  expect(seen.requests.filter(url => url.includes('/tools/index'))).toEqual([]);
  await assertClean(seen);
});

test('descriptor list: the tool console offers all seven tools', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await expect(page.locator('#tool-select option').first()).toBeAttached();
  const names = await page.locator('#tool-select option').allTextContents();
  expect([...names].sort()).toEqual([...SEVEN_TOOLS].sort());
  await assertClean(seen);
});

test('escape: hostile telemetry text renders as literal text, creates no element, runs no script', async ({ page, daemon }) => {
  const seen = observe(page);
  await daemon.appendTelemetry('a', { function: HOSTILE });
  await page.goto(`${daemon.origin}/#telemetry`);
  await page.locator('#project-select').selectOption(daemon.repos.a.id);

  // The literal characters are visible as text in the Function cell.
  const cell = page.getByRole('cell', { name: HOSTILE, exact: true });
  await expect(cell).toBeVisible({ timeout: 15_000 });

  // No element or attribute was created from the payload.
  expect(await page.locator('img[src="x"]').count()).toBe(0);
  expect(await page.locator('img[onerror]').count()).toBe(0);
  expect(await cell.locator('img').count()).toBe(0);
  // No script ran.
  expect(await page.evaluate(() => window.__pwned)).toBeUndefined();
  // No dialog or page/console error was raised.
  await assertClean(seen);
});
