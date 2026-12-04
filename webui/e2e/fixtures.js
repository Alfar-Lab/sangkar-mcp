import { execFile, spawn } from 'node:child_process';
import { appendFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import net from 'node:net';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test as base } from '@playwright/test';

const WEBUI_DIR = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const SANGKAR_BIN = process.env.SANGKAR_BIN || resolve(WEBUI_DIR, '../rust/target/debug/sangkar');

// Repos "a" and "b" share the basename "app" so identity must come from the root path.
// Repo "c" is registered but never indexed, for the empty-index state.
const SOURCES = {
  a: {
    'src/main.rs': 'fn run() {\n    helper();\n}\n\nfn helper() {}\n\nfn sink() {}\n',
    'src/extra.rs': 'fn spare() {}\n',
  },
  b: { 'src/lib.rs': 'pub fn greet() {}\n' },
  c: { 'src/lib.rs': 'pub fn nothing() {}\n' },
};
const INDEXED = ['a', 'b'];

function sh(file, args, env) {
  return new Promise((ok, fail) => {
    execFile(file, args, { env, timeout: 60_000 }, (error, stdout, stderr) => {
      if (error) fail(new Error(`${file} ${args.join(' ')} failed: ${stderr || error.message}`));
      else ok(stdout);
    });
  });
}

const sleep = ms => new Promise(ok => setTimeout(ok, ms));

// Refuse to run unless HOME and SANGKAR_HOME both resolve inside the temp dir and not to the real home.
// This is the guard against writing the real user registry (sangkar.json under $HOME).
function assertIsolated(env, tmp) {
  const real = resolve(homedir());
  for (const key of ['HOME', 'SANGKAR_HOME']) {
    const value = resolve(env[key] ?? '');
    if (!value.startsWith(resolve(tmp) + sep) || value === real) {
      throw new Error(`fixture isolation failed: ${key}=${env[key]} is not inside temp dir ${tmp}`);
    }
  }
  if (resolve(env.HOME) !== resolve(env.SANGKAR_HOME)) {
    throw new Error(`fixture isolation failed: HOME (${env.HOME}) differs from SANGKAR_HOME (${env.SANGKAR_HOME})`);
  }
}

// Port 0 means the OS picks the port; `daemon status --json` reports the bound URL once the report server is up.
async function readReportUrl(child, env, logs) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`daemon exited ${child.exitCode}: ${logs()}`);
    const out = await sh(SANGKAR_BIN, ['daemon', 'status', '--json'], env).catch(() => '');
    for (const line of out.split('\n')) {
      try {
        const status = JSON.parse(line);
        if (status?.report?.url) return status.report.url;
      } catch {
        // Not the status line; keep scanning.
      }
    }
    await sleep(100);
  }
  throw new Error(`daemon did not report a URL within 15s: ${logs()}`);
}

function assertPortRefused(port) {
  return new Promise((ok, fail) => {
    const socket = net.connect(port, '127.0.0.1');
    socket.once('connect', () => {
      socket.destroy();
      fail(new Error(`daemon still accepting connections on 127.0.0.1:${port} after teardown`));
    });
    socket.once('error', error => (error.code === 'ECONNREFUSED' ? ok() : fail(error)));
  });
}

// The password the `secured` fixture sets, so the specs read it from the fixture and never restate it.
const SECURED_PASSWORD = 'tunnel-pass-9f3a2b7c1d';

// One boot for both fixtures. `password` is the WebUI password this daemon must enforce; the default
// fixture passes null. The inherited SANGKAR_PASSWORD is deleted before that, so an exported value in the
// developer's shell cannot silently turn the whole dashboard suite into a locked page.
async function bootDaemon(use, { password }) {
  const tmp = await mkdtemp(join(tmpdir(), 'sangkar-e2e-'));
  const home = join(tmp, 'home');
  // HOME is isolated too: the `repo` verb resolves its registry from $HOME, the daemon from SANGKAR_HOME.
  const env = {
    ...process.env,
    HOME: home,
    SANGKAR_HOME: home,
    XDG_CONFIG_HOME: join(tmp, 'config'),
    XDG_DATA_HOME: join(tmp, 'data'),
    XDG_STATE_HOME: join(tmp, 'state'),
  };
  delete env.SANGKAR_TELEMETRY;
  delete env.SANGKAR_PASSWORD;
  if (password) env.SANGKAR_PASSWORD = password;

  let child = null;
  let port = null;
  let output = '';
  try {
    assertIsolated(env, tmp);
    await mkdir(home, { recursive: true });

    const repos = {};
    for (const key of Object.keys(SOURCES)) {
      const root = join(tmp, key, key === 'c' ? 'empty' : 'app');
      for (const [rel, body] of Object.entries(SOURCES[key])) {
        await mkdir(dirname(join(root, rel)), { recursive: true });
        await writeFile(join(root, rel), body);
      }
      await sh('git', ['init', '-q', root], env);
      await sh(SANGKAR_BIN, ['repo', 'add', root], env);
      await sh(SANGKAR_BIN, ['repo', 'config', root, '--watch', 'false', '--telemetry', 'true'], env);
      repos[key] = { root };
    }
    for (const key of INDEXED) {
      await sh(SANGKAR_BIN, ['index', '--yes', '--repo-root', repos[key].root], env);
    }

    child = spawn(SANGKAR_BIN, ['daemon', 'run', '--port', '0'], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    child.stdout.on('data', chunk => (output += chunk));
    child.stderr.on('data', chunk => (output += chunk));
    const url = await readReportUrl(child, env, () => output);
    const parsed = new URL(url);
    const origin = parsed.origin;
    port = Number(parsed.port);

    // A secured daemon answers 401 to everything but the login route, so the fixture logs in before it
    // maps repo ids. Node's fetch sends no Origin and the login route refuses a missing one, so it is
    // written out explicitly: the server compares it against the request's Host.
    let token = null;
    if (password) {
      const login = await fetch(`${origin}/webui/api/session`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Origin: origin },
        body: JSON.stringify({ password }),
      });
      const session = await login.json().catch(() => null);
      if (login.status !== 200 || session?.required !== true || typeof session.token !== 'string') {
        throw new Error(`secured daemon login failed: ${login.status} ${JSON.stringify(session)}`);
      }
      token = session.token;
    }

    const listing = await fetch(`${origin}/webui/api/projects`, {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!listing.ok) throw new Error(`daemon projects listing failed: ${listing.status} ${await listing.text()}`);
    const { projects } = await listing.json();
    for (const key of Object.keys(SOURCES)) {
      repos[key].id = projects.find(project => project.root === repos[key].root)?.id;
      if (!repos[key].id) throw new Error(`repo ${key} (${repos[key].root}) not listed by daemon projects`);
    }

    await use({
      origin,
      port,
      password: password ?? null,
      token,
      repos,
      // Appends one execution record to the repo's telemetry file, the layout the daemon reads.
      async appendTelemetry(key, record) {
        const dir = join(repos[key].root, '.sangkar', 'telemetry');
        await mkdir(dir, { recursive: true });
        const now = new Date().toISOString();
        const line = {
          timestamp: now,
          function: 'search',
          args: [],
          status: 'ok',
          exit_code: 0,
          error_code: null,
          exit_message: null,
          duration_ms: 1,
          ...record,
        };
        await appendFile(join(dir, `${now.slice(0, 10)}.jsonl`), `${JSON.stringify(line)}\n`);
      },
    });
  } finally {
    if (child && child.exitCode === null) {
      const exited = new Promise(ok => child.once('exit', ok));
      child.kill('SIGINT');
      const force = setTimeout(() => child.kill('SIGKILL'), 10_000);
      await exited;
      clearTimeout(force);
    }
    if (port !== null) await assertPortRefused(port);
    await rm(tmp, { recursive: true, force: true });
  }
}

export const test = base.extend({
  daemon: async ({}, use) => bootDaemon(use, { password: null }),
  secured: async ({}, use) => bootDaemon(use, { password: SECURED_PASSWORD }),
});

export { expect } from '@playwright/test';
