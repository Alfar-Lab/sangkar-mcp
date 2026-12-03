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
    // The browser asks for /favicon.ico by default; index.html declares no icon.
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

test('graph: selecting a symbol renders its one-hop callers and callees from trace', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.a);
  await page.locator('button[aria-label="src/main.rs"]').click();
  await page.locator(`button[title="${MAIN_QN}"]`).click();
  // Real trace output: run calls helper, and the module contains helper: 2 incoming, 0 outgoing.
  await expect(page.getByRole('img', { name: `2 incoming and 0 outgoing neighbours of ${MAIN_QN}` })).toBeVisible();
  await expect(page.getByRole('list', { name: 'Relationships' })).toContainText('src/main.rs::run');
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

test('index confirmed: Confirm runs tools/index and shows the result', async ({ page, daemon }) => {
  const seen = observe(page);
  await openSangkar(page, daemon.origin, daemon.repos.c);
  await runTool(page, 'index');
  await expect(page.getByRole('alert').filter({ hasText: 'Index this registered project?' })).toBeVisible();
  await expect(page.getByText(`Root: ${daemon.repos.c.root}`)).toBeVisible();

  const response = page.waitForResponse(res => res.url().endsWith('/tools/index') && res.request().method() === 'POST');
  await page.getByRole('button', { name: 'Confirm index', exact: true }).click();
  const body = await (await response).json();
  expect(body.status).toBe('ok');
  await expect(page.getByText('Status:')).toBeVisible();
  await assertClean(seen);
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
  await page.goto(`${daemon.origin}/`);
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
