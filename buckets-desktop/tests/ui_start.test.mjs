// SPDX-License-Identifier: MIT
// The window must show the app after start, not just its background colour.
//
// Serves ui/ with a stand-in for the Tauri bridge (answers from
// fixtures/canalgame.json), loads it in headless Chromium and reads the DOM.
// No npm packages: run with `node --test tests/` from buckets-desktop/.
// Needs chromium or google-chrome on PATH (or CHROME=/path/to/chrome).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const ui = path.join(here, '..', 'ui');
const fixture = JSON.parse(await readFile(path.join(here, 'fixtures', 'canalgame.json'), 'utf8'));

function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    for (const name of ['chromium', 'chromium-browser', 'google-chrome-stable', 'google-chrome']) {
      if (existsSync(path.join(dir, name))) return path.join(dir, name);
    }
  }
  return null;
}
const chrome = findChrome();

/** A page script that plays the Tauri bridge. `scenario` picks the answers. */
function bridge(scenario) {
  const status = {
    repo: fixture.repo, error: null, me: 'alex@studio', recent: [], cli: {},
    settings: { theme: 'dark' }, open: scenario.open ?? null,
  };
  return `<script>
    const status = ${JSON.stringify(status)};
    const board = ${JSON.stringify(fixture.board)};
    const boardError = ${JSON.stringify(scenario.boardError ?? null)};
    window.__TAURI__ = { core: { invoke: async (cmd) => {
      switch (cmd) {
        case 'app_status': return status;
        case 'board': if (boardError) throw boardError; return board;
        case 'bucket_files': return { files: [] };
        case 'bucket_history': return [];
        case 'commit_manifest': return [];
        case 'activity': return [];
        default: throw new Error('not in test: ' + cmd);
      }
    } } };
  </script>`;
}

const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.svg': 'image/svg+xml' };

async function serve(scenario) {
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://x');
    const rel = url.pathname === '/' ? 'index.html' : decodeURIComponent(url.pathname.slice(1));
    const file = path.join(ui, rel);
    if (!file.startsWith(ui)) { res.writeHead(403).end(); return; }
    try {
      let body = await readFile(file);
      if (rel === 'index.html') body = body.toString().replace('<head>', `<head>${bridge(scenario)}`);
      res.writeHead(200, { 'content-type': types[path.extname(file)] || 'application/octet-stream' }).end(body);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  return server;
}

async function domAfterStart(scenario = {}) {
  const server = await serve(scenario);
  const profile = mkdtempSync(path.join(tmpdir(), 'buckets-ui-test-'));
  try {
    const { port } = server.address();
    const html = await new Promise((resolve, reject) => {
      execFile(chrome, [
        '--headless', '--no-sandbox', '--disable-gpu', `--user-data-dir=${profile}`,
        '--window-size=1600,1000', '--virtual-time-budget=5000', '--dump-dom',
        `http://127.0.0.1:${port}/`,
      ], { timeout: 60000, maxBuffer: 64 * 1024 * 1024 }, (err, out) => (err ? reject(err) : resolve(out)));
    });
    return html;
  } finally {
    server.close();
    rmSync(profile, { recursive: true, force: true });
  }
}

const rootOf = (html) => html.match(/<div id="root">([\s\S]*?)<\/div>\s*<div id="overlay">/)?.[1] ?? html;

test('start draws the app without BUCKETS_OPEN', { skip: !chrome && 'no chromium on PATH' }, async () => {
  const html = await domAfterStart();
  const root = rootOf(html);
  assert.match(root, /class="app"/, 'the app shell was never drawn');
  assert.match(root, /class="topbar"/);
  assert.match(root, /canalgame/, 'repository name missing from the page');
  for (const b of fixture.board.buckets.slice(0, 3)) assert.ok(html.includes(b.name), `bucket ${b.name} not shown`);
});

test('start still draws when the board fails to load', { skip: !chrome && 'no chromium on PATH' }, async () => {
  const html = await domAfterStart({ boardError: 'database is down' });
  assert.match(rootOf(html), /class="app"/, 'a board error left the window empty');
  assert.match(html, /database is down/, 'the error was not shown');
});

test('start with BUCKETS_OPEN still draws', { skip: !chrome && 'no chromium on PATH' }, async () => {
  const html = await domAfterStart({ open: 'view=map,level=groups' });
  assert.match(rootOf(html), /class="app"/);
});
