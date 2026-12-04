import { expect, test } from './fixtures.js';

// `dashboard.spec.js` observes failed requests and treats any non-`not_indexed` API error as a defect.
// Here the 401s are the flow itself, so this spec asserts them instead of counting them.

const dialog = page => page.getByRole('dialog', { name: 'Password required' });
const passwordField = page => page.getByLabel('Password', { exact: true });
const unlockButton = page => page.getByRole('button', { name: 'Unlock', exact: true });

async function unlock(page, secured) {
  await passwordField(page).fill(secured.password);
  await unlockButton(page).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page.locator('#project-select')).toBeVisible();
}

test('secured: first open shows only the password dialog and the API answers 401', async ({ page, secured }) => {
  await page.goto(`${secured.origin}/`);

  await expect(dialog(page)).toBeVisible();
  await expect(passwordField(page)).toBeFocused();
  await expect(passwordField(page)).toHaveAttribute('type', 'password');
  await expect(passwordField(page)).toHaveAttribute('autocomplete', 'current-password');
  await expect(unlockButton(page)).toBeDisabled();
  // Nothing of the dashboard is mounted behind the gate, so there is no project to select.
  await expect(page.locator('#project-select')).toHaveCount(0);
  await expect(page.getByRole('heading', { name: 'Explorer' })).toHaveCount(0);

  // Absolute URLs: the suite sets no baseURL, and an APIRequestContext never carries the page's token.
  const projects = await page.request.get(`${secured.origin}/webui/api/projects`);
  expect(projects.status()).toBe(401);
  expect((await projects.json()).error.code).toBe('unauthorized');

  // Static assets and the health probe stay open; that is what lets the shell ask for a password at all.
  const health = await page.request.get(`${secured.origin}/healthz`);
  expect(health.status()).toBe(200);
  expect(await health.text()).toBe('ok');
  const shell = await page.request.get(`${secured.origin}/`);
  expect(shell.status()).toBe(200);
  expect(await shell.text()).toContain('<div id="app">');
});

test('secured: a wrong password is refused and the dialog cannot be dismissed', async ({ page, secured }) => {
  await page.goto(`${secured.origin}/`);

  await passwordField(page).fill('wrong-password');
  await expect(unlockButton(page)).toBeEnabled();
  await unlockButton(page).click();
  await expect(page.getByRole('alert')).toHaveText('Incorrect password.');

  await expect(dialog(page)).toBeVisible();
  await expect(page.locator('#project-select')).toHaveCount(0);
  await expect(passwordField(page)).toHaveValue('wrong-password');

  // No close affordance and no Escape handler: the gate is the only way in and out.
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toBeVisible();
});

test('secured: the password opens the dashboard and the session survives a reload', async ({ page, secured }) => {
  await page.goto(`${secured.origin}/`);
  await unlock(page, secured);
  // The Explorer only renders for a selected project, so it proves /projects answered with the token.
  await expect(page.getByRole('heading', { name: 'Explorer' })).toBeVisible();

  // Same page, same context: the second load can only pass because localStorage held the session.
  await page.reload();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page.locator('#project-select')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Explorer' })).toBeVisible();
});

test('secured: a corrupt stored session brings the dialog back', async ({ page, secured }) => {
  await page.addInitScript(() => {
    try {
      localStorage.setItem('sangkar.session', 'not-a-session');
    } catch {
      // A browser that refuses storage cannot hold a corrupt session either; the default applies.
    }
  });

  await page.goto(`${secured.origin}/`);
  await expect(dialog(page)).toBeVisible();
  await expect(page.locator('#project-select')).toHaveCount(0);
});

test('secured: a token the server refuses sends the dashboard back to the dialog', async ({ page, secured }) => {
  await page.goto(`${secured.origin}/`);
  await unlock(page, secured);
  await expect(page.getByRole('heading', { name: 'Explorer' })).toBeVisible();

  // A token of the right shape that this password never minted stands in for one invalidated by a password
  // change: the client accepts it, the server does not, and the 401 must relock the shell and drop it.
  await page.evaluate(() => {
    const expiresAt = Math.floor(Date.now() / 1000) + 3600;
    localStorage.setItem('sangkar.session', JSON.stringify({ token: `v1.${expiresAt}.${'0'.repeat(64)}`, expires_at: expiresAt }));
  });
  await page.reload();

  await expect(dialog(page)).toBeVisible();
  await expect(page.locator('#project-select')).toHaveCount(0);
  const stored = await page.evaluate(() => localStorage.getItem('sangkar.session'));
  expect(stored, 'the refused session is cleared').toBeNull();
});

test('secured: the stored session is a token pair and never the password', async ({ page, secured }) => {
  await page.goto(`${secured.origin}/`);
  await unlock(page, secured);

  const storage = await page.evaluate(() => ({ ...localStorage }));
  expect(storage['sangkar.session'], 'session key').toBeDefined();

  const session = JSON.parse(storage['sangkar.session']);
  expect(Object.keys(session).sort()).toEqual(['expires_at', 'token']);
  expect(typeof session.token).toBe('string');
  expect(session.token.startsWith('v1.')).toBe(true);
  expect(typeof session.expires_at).toBe('number');
  expect(session.expires_at).toBeGreaterThan(Math.floor(Date.now() / 1000));

  // No storage key of this origin may hold the password, not just the session entry.
  expect(JSON.stringify(storage)).not.toContain(secured.password);
});
