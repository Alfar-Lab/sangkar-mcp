import { existsSync } from 'node:fs';
import { defineConfig } from '@playwright/test';

// Browser choice, first match wins:
//   CHROME_BIN                  explicit Chrome/Chromium executable (launchOptions.executablePath)
//   /opt/google/chrome/chrome   installed Google Chrome, via Playwright channel "chrome"
//   otherwise                   Playwright's own Chromium (`npx playwright install chromium`)
// The daemon binary defaults to rust/target/debug/sangkar; set SANGKAR_BIN to use another build.
const chromeBin = process.env.CHROME_BIN || '';
const useStableChrome = !chromeBin && existsSync('/opt/google/chrome/chrome');

export default defineConfig({
  testDir: './e2e',
  fullyParallel: true,
  workers: 2,
  forbidOnly: !!process.env.CI,
  retries: 0,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: 'list',
  use: {
    trace: 'retain-on-failure',
    ...(chromeBin ? { launchOptions: { executablePath: chromeBin } } : {}),
    ...(useStableChrome ? { channel: 'chrome' } : {}),
  },
});
