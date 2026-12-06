import { api, working, object } from './api.js';
import { icon } from './icons.js';
import { showFile, disposeViewer } from './viewer.js';
import {
  esc, ago, clock, dayLabel, bytes, avatar, splitPath, kindColor, kindIcon,
  statusGlyph, toast, modal, confirmBox, menu, fileKind,
} from './util.js';
import {
  derive, mapHTML, zoomSlider, legend, LEVELS, LEVEL_ALIAS, STATE, stateOf, stepIndex, holderStats,
} from './map.js';
import { flowHTML, connectionsHTML, filesHTML, filesNeeds, pickCenter } from './views.js';

const root = document.getElementById('root');

// Keep the last script errors around for diagnostics (and end-to-end tests).
window.__errors = [];
window.addEventListener('error', (e) => window.__errors.push(String(e.message)));
window.addEventListener('unhandledrejection', (e) => window.__errors.push(String(e.reason)));

const S = {
  status: null,
  board: null,
  order: [],          // bucket ids in pipeline order
  colors: {},         // bucket id -> colour
  view: 'map',        // waiting | map | pipeline | list | activity | locks | bucket
  model: null,        // the semilattice of buckets (map.js derive)
  bucketId: null,
  tab: 'overview',    // overview | changes | files | history
  mapSel: null,       // bucket selected on the map
  mapFiles: {},       // bucket id -> files, loaded for the Files zoom level
  thumbs: new Map(),  // "bucket|path|hash" -> data URL
  manifests: new Map(),
  files: null,        // BucketFiles for the open bucket
  history: null,
  commitId: null,
  commitChanges: null,
  selected: null,     // selected file path
  checked: new Set(), // files ticked in the Files tab
  pebbles: new Set(), // pebbles ticked on the board
  showDone: new Set(),
  filter: '',
  fileFilter: 'all',
  lockFilter: 'all',
  activity: null,
  draft: {},          // commit message drafts per bucket
  busy: false,
};

const prefs = (() => { try { return JSON.parse(localStorage.getItem('ui') || '{}'); } catch { return {}; } })();
const savePrefs = () => { try { localStorage.setItem('ui', JSON.stringify(prefs)); } catch { /* ignore */ } };
// Map settings are kept per repository.
const repoPrefs = () => {
  const key = S.status?.repo?.root || '';
  prefs.repos = prefs.repos || {};
  prefs.repos[key] = prefs.repos[key] || { level: 'groups', lens: null, filter: 'all', show: { locks: true, uncommitted: true }, hidden: [], mine: [] };
  const r = prefs.repos[key];
  if (LEVEL_ALIAS[r.level]) r.level = LEVEL_ALIAS[r.level];
  if (!LEVELS.includes(r.level)) r.level = 'groups';
  return r;
};
const myBuckets = () => new Set((repoPrefs().mine || []).filter((id) => bucketById(id)));

// ---------------- theme ----------------

function applyTheme() {
  const pref = S.status?.settings?.theme || 'dark';
  const dark = pref === 'dark' || (pref === 'system' && matchMedia('(prefers-color-scheme: dark)').matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', applyTheme);

// ---------------- data ----------------

const bucketById = (id) => S.board?.buckets.find((b) => b.id === id);
const nameOf = (id) => bucketById(id)?.name ?? 'unknown';

function pipelineOrder(board) {
  if (S.model) {
    // Producers before consumers, by the same flow rank the map uses.
    return [...board.buckets.map((b) => b.id)].sort((a, b) => S.model.rank.get(a) - S.model.rank.get(b));
  }
  // Producers before consumers: an expectation "from A in B" draws A -> B.
  const ids = board.buckets.map((b) => b.id);
  const indeg = Object.fromEntries(ids.map((id) => [id, 0]));
  const out = Object.fromEntries(ids.map((id) => [id, new Set()]));
  for (const e of board.expectations) {
    if (e.fromBucketId && e.fromBucketId !== e.bucketId && out[e.fromBucketId] && !out[e.fromBucketId].has(e.bucketId)) {
      out[e.fromBucketId].add(e.bucketId);
      indeg[e.bucketId]++;
    }
  }
  const order = []; const queue = ids.filter((id) => indeg[id] === 0);
  while (queue.length) {
    const id = queue.shift(); order.push(id);
    for (const n of out[id]) if (--indeg[n] === 0) queue.push(n);
  }
  for (const id of ids) if (!order.includes(id)) order.push(id); // cycles: keep creation order
  return order;
}

/** Load the board. Returns false when nothing changed since the last load. */
async function loadBoard(preloaded = null) {
  const board = preloaded || await api.board();
  const key = JSON.stringify(board);
  if (key === S.boardKey) return false;
  S.boardKey = key;
  S.board = board;
  S.model = derive(board);
  S.order = pipelineOrder(board);
  S.colors = S.model.colors;
  if (S.mapSel && !bucketById(S.mapSel)) S.mapSel = null;
  for (const id of [...S.pebbles]) if (!board.pebbles.some((p) => p.id === id && p.status === 'active')) S.pebbles.delete(id);
  return true;
}

async function loadBucket(keepSelection = false) {
  const id = S.bucketId;
  const [files, history] = await Promise.all([api.files(id), api.history(id)]);
  if (S.bucketId !== id) return;
  S.files = files; S.history = history;
  if (!keepSelection) { S.selected = null; S.commitId = null; S.commitChanges = null; }
  if (S.commitId && !history.some((c) => c.id === S.commitId)) { S.commitId = null; S.commitChanges = null; }
}

async function refresh({ quiet = false } = {}) {
  try {
    const changed = await loadBoard();
    // A quiet refresh that found nothing new leaves the page alone, so a
    // drag or a zoom in progress is not interrupted.
    if (quiet && !changed && ['map', 'list', 'pipeline', 'waiting', 'locks'].includes(S.view)) return;
    if (S.view === 'bucket' && S.bucketId) {
      if (!bucketById(S.bucketId)) { S.view = 'map'; S.bucketId = null; } else await loadBucket(true);
    }
    if (S.view === 'activity') S.activity = await api.activity();
    if (S.view === 'map' && repoPrefs().level === 'files') { S.mapFiles = {}; await loadFilesNeeds(); }
    render({ keepViewer: true });
  } catch (e) {
    if (!quiet) toast(String(e), 'err');
  }
}

async function act(action, okText) {
  if (S.busy) return null;
  S.busy = true; document.body.style.cursor = 'progress';
  try {
    const { result, warnings } = await api.action(action);
    if (okText) toast(typeof okText === 'function' ? okText(result) : okText);
    for (const w of warnings || []) toast(w, 'warn', 12000);
    await refresh({ quiet: true });
    return result ?? true;
  } catch (e) {
    toast(String(e), 'err');
    return null;
  } finally {
    S.busy = false; document.body.style.cursor = '';
  }
}

// ---------------- shell ----------------

function render(opts = {}) {
  if (!S.status?.repo) { renderWelcome(); return; }
  const viewerHost = document.getElementById('viewer');
  const keep = opts.keepViewer && viewerHost && viewerHost.dataset.key === viewerKey();
  const saved = keep ? viewerHost : null;
  if (!saved) disposeViewer();
  const scroll = [...document.querySelectorAll('[data-scroll]')].map((el) => [el.dataset.scroll, el.scrollTop, el.scrollLeft]);

  root.innerHTML = `<div class="app">${topbar()}${sidebar()}<main class="main">${mainView()}</main></div>`;
  wireMap();

  for (const [k, top, left] of scroll) {
    const el = document.querySelector(`[data-scroll="${k}"]`);
    if (el) { el.scrollTop = top; el.scrollLeft = left; }
  }
  const host = document.getElementById('viewer');
  if (host) {
    if (saved) host.replaceWith(saved); else mountViewer(host);
  }
  const msg = document.getElementById('commit-msg');
  if (msg && opts.focusCommit) msg.focus();
  hydrateThumbs();
}

function topbar() {
  const { repo, me } = S.status;
  const remote = repo.remote;
  const mine = [...myBuckets()].map(nameOf);
  return `<header class="topbar">
    <div class="brand"><img src="assets/logo.png" alt="">Buckets</div>
    <button class="repo-switch" data-act="repo-menu" title="${esc(repo.root)}">
      ${icon('folder')}<span class="name">${esc(repo.name)}</span>${icon('chevronDown', 'sm')}
    </button>
    <div class="spacer"></div>
    <button class="jump" data-act="palette">${icon('search', 'sm')}<span class="grow">Jump to a bucket, file or expectation</span><span class="kbd">Ctrl K</span></button>
    <div class="spacer"></div>
    <div class="sync ${remote ? 'on' : ''}" title="${remote ? `Remote store: ${esc(remote)}` : 'No remote store set. Set one in Settings.'}"><span class="led"></span>${remote ? `Remote store <span class="faint">${esc(shortPath(remote))}</span>` : 'No remote store'}</div>
    <button class="btn sm" data-act="push" title="Copy committed objects to the remote store" ${remote ? '' : 'disabled'}>${icon('upload', 'sm')}Push</button>
    <button class="btn icon sm ghost" data-act="refresh" title="Refresh (Ctrl+R)">${icon('refresh', 'sm')}</button>
    <button class="btn icon sm ghost" data-act="settings" title="Settings">${icon('settings', 'sm')}</button>
    <button class="me" data-act="my-buckets" title="Locks and commits are made as ${esc(me)}. Click to choose the buckets you work in.">${avatar(me)}${esc(me.split('@')[0])}${mine.length ? `<span class="faint">· ${esc(mine.slice(0, 2).join(', '))}${mine.length > 2 ? ` +${mine.length - 2}` : ''}</span>` : ''}</button>
  </header>`;
}

const shortPath = (p) => (p.length > 34 ? `…${p.slice(-32)}` : p);

/** Expectations that need something from me: deliveries to accept in my
 *  buckets, and requests my buckets have to deliver. */
function waitingOnMe() {
  const mine = myBuckets();
  if (!S.board || !mine.size) return { accept: [], deliver: [] };
  const inside = (id) => mine.has(id) || [...mine].some((m) => S.model.leavesOf(m).has(id));
  const accept = S.board.expectations.filter((e) => stateOf(e) === 'delivered' && inside(e.bucketId));
  const deliver = S.board.expectations.filter((e) => ['pending', 'working', 'blocked'].includes(stateOf(e)) && inside(e.fromBucketId || e.bucketId));
  return { accept, deliver };
}

function sidebar() {
  const b = S.board;
  const m = S.model;
  const myLocks = b ? b.locks.filter((l) => l.mine).length : 0;
  const nav = (view, ic, label, count = '', cls = '') => `<button class="nav-item ${S.view === view ? 'active' : ''}" data-act="nav" data-view="${view}">${icon(ic)}${label}${count !== '' ? `<span class="count ${cls}">${count}</span>` : ''}</button>`;
  const w = waitingOnMe();
  const waiting = w.accept.length + w.deliver.length;
  const hidden = new Set(repoPrefs().hidden || []);
  const holders = m && !m.flat ? m.holders.map((h) => {
    const bk = bucketById(h);
    const on = S.view === 'bucket' && S.bucketId === h;
    return `<div class="nav-item holder-row ${on ? 'active' : ''}" data-act="open-bucket" data-id="${h}">
      <span class="sq" style="--c:${S.colors[h]}"></span><span class="ellipsis grow">${esc(bk.name)}</span>
      <span class="count">${m.members.get(h).size}</span>
      <button class="eye ${hidden.has(h) ? 'off' : ''}" data-act="holder-eye" data-id="${h}" title="${hidden.has(h) ? 'Show' : 'Hide'} this region on the map">${icon('eye', 'sm')}</button>
    </div>`;
  }).join('') : '';
  const work = (b && m ? m.leaves.slice().sort((x, y) => S.order.indexOf(x) - S.order.indexOf(y)).map(bucketById) : []).map((bk) => {
    const n = bk.changes.added + bk.changes.modified + bk.changes.deleted;
    const todo = b.expectations.filter((e) => (e.fromBucketId || e.bucketId) === bk.id && ['pending', 'working', 'blocked'].includes(stateOf(e))).length;
    const locks = b.locks.filter((l) => l.bucketId === bk.id).length;
    const dots = m.flat ? '' : m.directHolders(bk.id).map((h) => `<span class="mdot" style="--c:${S.colors[h]}" title="in ${esc(nameOf(h))}"></span>`).join('');
    return `<button class="nav-item ${S.view === 'bucket' && S.bucketId === bk.id ? 'active' : ''}" data-act="open-bucket" data-id="${bk.id}" title="${n ? `${n} uncommitted · ` : ''}${todo} to deliver">
      <span class="dot" style="--c:${S.colors[bk.id]}"></span><span class="ellipsis grow">${esc(bk.name)}</span>
      <span class="mdots">${dots}</span>
      <span class="badges">${locks ? `<span class="pill lock">${icon('lock', 'sm')}${locks}</span>` : ''}${todo ? `<span class="pill pending" title="${todo} to deliver">${todo}</span>` : ''}${n ? `<span class="pill modified" title="${n} uncommitted">${n}</span>` : ''}</span>
    </button>`;
  }).join('');
  const remote = S.status.repo.remote;
  return `<aside class="sidebar">
    <div class="side-scroll">
    ${nav('waiting', 'inbox', 'Waiting on me', waiting || '', 'warn')}
    ${nav('map', 'map', 'Expectation map')}
    ${nav('pipeline', 'board', 'Board')}
    ${nav('activity', 'activity', 'Activity')}
    ${nav('locks', 'lock', 'Locks', b ? `${myLocks ? `${myLocks} mine · ` : ''}${b.locks.length}` : '')}
    ${holders ? `<div class="nav-label">Overlapping buckets<button class="btn icon sm ghost" data-act="new-bucket" data-holder="1" title="New holding bucket">${icon('plus', 'sm')}</button></div>${holders}` : ''}
    <div class="nav-label">${m && !m.flat ? 'Work buckets' : 'Buckets'}<button class="btn icon sm ghost" data-act="new-bucket" title="New bucket">${icon('plus', 'sm')}</button></div>
    ${work || '<div class="muted" style="padding:6px 10px">No buckets yet</div>'}
    </div>
    <div class="store-card">
      <div class="row">${icon('box', 'sm')}<b>Files live in the object store</b></div>
      <div class="mono faint ellipsis" title="${esc(remote || '')}">${remote ? `remote · ${esc(shortPath(remote))}` : `${esc(S.status.repo.name)}/.buckets/objects`}</div>
      <div class="row"><button class="pill lock" data-act="nav" data-view="locks">${icon('lock', 'sm')}${b ? b.locks.length : 0} locks</button>${remote ? '' : '<button class="pill plain" data-act="settings">Set remote</button>'}</div>
    </div>
  </aside>`;
}

function mainView() {
  if (!S.board) return `<div class="loading"><div class="spinner"></div>Reading repository…</div>`;
  if (S.view === 'activity') return activityView();
  if (S.view === 'locks') return locksView();
  if (S.view === 'bucket') return bucketView();
  if (S.view === 'waiting') return waitingView();
  if (S.view === 'pipeline') return pipelineView();
  if (S.view === 'list') return listView();
  return mapView();
}

// ---------------- expectation map ----------------

function viewSwitch() {
  const b = (v, ic, label) => `<button class="${S.view === v ? 'on' : ''}" data-act="nav" data-view="${v}">${icon(ic, 'sm')}${label}</button>`;
  return `<div class="seg">${b('map', 'map', 'Map')}${b('pipeline', 'board', 'Board')}${b('list', 'list', 'List')}</div>`;
}

function filteredExpectations() {
  const f = repoPrefs().filter || 'all';
  const all = S.board.expectations;
  const mine = myBuckets();
  const inMine = (id) => id && (mine.has(id) || [...mine].some((m) => S.model.leavesOf(m).has(id)));
  if (f === 'open') return all.filter((e) => stateOf(e) !== 'met');
  if (f === 'blocked') return all.filter((e) => stateOf(e) === 'blocked');
  if (f === 'mine') return all.filter((e) => inMine(e.bucketId) || inMine(e.fromBucketId));
  return all;
}

function mapToolbar(level = 'groups') {
  const p = repoPrefs();
  const all = S.board.expectations;
  const mine = myBuckets();
  const counts = {
    all: all.length,
    open: all.filter((e) => stateOf(e) !== 'met').length,
    mine: mine.size ? all.filter((e) => [e.bucketId, e.fromBucketId].some((id) => id && (mine.has(id) || [...mine].some((m) => S.model.leavesOf(m).has(id))))).length : 0,
    blocked: all.filter((e) => stateOf(e) === 'blocked').length,
  };
  const f = (k, label) => `<button class="${(p.filter || 'all') === k ? 'on' : ''}" data-act="map-filter" data-f="${k}">${label} <span class="n">${counts[k]}</span></button>`;
  const kinds = S.model.kinds;
  const lens = !S.model.flat && (kinds.length || S.model.holders.length) ? `<div class="seg"><span class="seg-label">Group by</span>
      <button class="${!p.lens ? 'on' : ''}" data-act="map-lens" data-lens="">All overlaps</button>
      ${kinds.map((k) => `<button class="${p.lens === k ? 'on' : ''}" data-act="map-lens" data-lens="${esc(k)}">${esc(k[0].toUpperCase() + k.slice(1))}</button>`).join('')}</div>` : '';
  const show = (k, ic, label) => `<button class="toggle ${p.show?.[k] ? 'on' : ''}" data-act="map-show" data-k="${k}">${ic ? icon(ic, 'sm') : ''}${label}</button>`;
  const groups = level === 'groups';
  return `<div class="map-toolbar">${viewSwitch()}
    ${groups ? `<div class="seg">${f('all', 'All')}${f('open', 'Open')}${mine.size ? f('mine', 'Mine') : ''}${f('blocked', 'Blocked')}</div>${lens}` : ''}
    <span class="grow"></span>
    ${groups ? `<span class="faint">Show</span>${show('locks', 'lock', 'Locks')}${show('uncommitted', '', 'Uncommitted')}` : ''}
  </div>`;
}

function mapView() {
  const p = repoPrefs();
  if (p.lens && !S.model.kinds.includes(p.lens)) p.lens = null;
  const flat = S.model.flat;
  const level = p.level;
  const ctx = {
    board: S.board, level: 'buckets', lens: p.lens || null, selected: S.mapSel,
    expectations: filteredExpectations(), show: p.show || { locks: true, uncommitted: true },
    hiddenHolders: new Set(p.hidden || []), files: S.mapFiles, thumbs: S.thumbs, repoName: S.status.repo.name,
    manifests: S.manifests, mine: myBuckets(),
  };
  const subs = {
    flow: 'Where work is stuck: every bucket in delivery order with its queue of open work. The longest open chain glows; the list on the right ranks what holds the most people up.',
    groups: flat
      ? 'How the work is organised. Every bucket is top level here, so the map is a plain flow from left to right.'
      : p.lens
        ? `Grouped by ${esc(p.lens)}: each bucket shows once, under one ${esc(p.lens)}. Its other buckets stay as "also in" tags.`
        : 'How the work is organised. A bucket can sit in several buckets at once, so they overlap like sets rather than nest like folders.',
    connections: 'One bucket up close: what it waits on, who depends on it and, further out, who depends on them. And the people to talk to.',
    files: 'One bucket\'s files: what came in, what went out to whom and at which commit, what changed since, and who holds the locks.',
  };
  let body;
  if (level === 'flow') body = `<div class="view-host" data-scroll="v-flow">${flowHTML(S.model, ctx)}</div>`;
  else if (level === 'connections') body = `<div class="view-host" data-scroll="v-conn">${connectionsHTML(S.model, ctx)}</div>`;
  else if (level === 'files') body = `<div class="view-host" data-scroll="v-files">${filesHTML(S.model, ctx)}</div>`;
  else {
    const sel = S.mapSel && bucketById(S.mapSel);
    let note = '';
    if (sel) {
      const hs = S.model.directHolders(sel.id).map(nameOf);
      const via = [...S.model.ancestors(sel.id)].filter((h) => !S.model.directHolders(sel.id).includes(h)).map(nameOf);
      note = `<div class="map-note">${icon('info', 'sm')}<span><b>${esc(sel.name)}</b> ${hs.length ? `is in ${esc(listWords(hs))}${via.length ? ` (and ${esc(listWords(via))} through them)` : ''}` : 'is top level'}${S.model.isHolder(sel.id) ? ` and holds ${S.model.members.get(sel.id).size} buckets` : ''}.</span>
        <button class="btn sm ghost" data-act="map-level" data-level="connections">Connections ${icon('arrowRight', 'sm')}</button></div>`;
    }
    body = `<div class="map-canvas" data-scroll="map" id="map-canvas"><div class="map-scale" id="map-scale">${mapHTML(S.model, ctx)}</div></div>${legend()}${note}`;
  }
  return `<div class="page-head"><div class="grow"><h1>Expectation map</h1><div class="sub">${subs[level]}</div></div>
      <button class="btn primary" data-act="new-expectation">${icon('plus', 'sm')}New expectation</button></div>
    ${mapToolbar(level)}
    <div class="map-wrap level-${level}">${body}${zoomSlider(level)}</div>`;
}

const listWords = (xs) => (xs.length <= 1 ? xs.join('') : `${xs.slice(0, -1).join(', ')} and ${xs[xs.length - 1]}`);

function stateBadge(e) {
  const st = stateOf(e);
  const text = st === 'delivered' ? `Delivered, waiting for ${nameOf(e.bucketId)}` : STATE[st].long;
  return `<span class="state-pill ${st}">${text}</span>`;
}

function listView() {
  const list = filteredExpectations();
  const order = ['blocked', 'delivered', 'working', 'pending', 'met'];
  const rows = [...list].sort((a, b) => order.indexOf(stateOf(a)) - order.indexOf(stateOf(b))).map((e) => {
    const from = e.fromBucketId || e.bucketId;
    return `<tr data-act="open-bucket" data-id="${from}" data-tab="overview">
      <td>${stateBadge(e)}</td>
      <td><div style="font-weight:500">${esc(e.description)}</div>${e.note ? `<div class="faint" style="font-size:12px">${esc(e.note)}</div>` : ''}</td>
      <td><span class="chip"><span class="dot" style="--c:${S.colors[from]}"></span>${e.fromBucketId ? esc(nameOf(from)) : 'own goal'}</span></td>
      <td><span class="chip"><span class="dot" style="--c:${S.colors[e.bucketId]}"></span>${esc(nameOf(e.bucketId))}</span></td>
      <td class="muted">${e.createdBy ? esc(e.createdBy.split('@')[0]) : ''}</td>
      <td class="muted">${ago(e.updatedAt || e.createdAt)}</td>
      <td class="actions">${stepButtons(e, true)}</td></tr>`;
  }).join('');
  return `<div class="page-head"><div class="grow"><h1>Expectations</h1><div class="sub">Every expectation in this repository, the ones that need someone first.</div></div>
      <button class="btn primary" data-act="new-expectation">${icon('plus', 'sm')}New expectation</button></div>
    ${mapToolbar()}
    <div class="page-body" data-scroll="list">${rows ? `<table class="table"><thead><tr><th>State</th><th>What</th><th>Delivered by</th><th>Needed by</th><th>Asked by</th><th>Updated</th><th></th></tr></thead><tbody>${rows}</tbody></table>`
      : `<div class="empty">${icon('checkCircle')}<div class="big">Nothing here</div></div>`}</div>`;
}

function waitingView() {
  const mine = myBuckets();
  if (!mine.size) {
    return `<div class="page-head"><div class="grow"><h1>Waiting on me</h1><div class="sub">Deliveries to check and requests to deliver, for the buckets you work in.</div></div></div>
      <div class="page-body"><div class="empty">${icon('inbox')}<div class="big">Which buckets do you work in?</div><div>Pick them once and this page lists what is waiting on you.</div>
      <button class="btn primary" style="margin-top:10px" data-act="my-buckets">${icon('check', 'sm')}Choose my buckets</button></div></div>`;
  }
  const w = waitingOnMe();
  const row = (e) => {
    const from = e.fromBucketId || e.bucketId;
    return `<div class="wait-row" data-act="open-bucket" data-id="${stateOf(e) === 'delivered' ? e.bucketId : from}" data-tab="overview">
      <span class="state-ico ${stateOf(e)}">${icon(STATE[stateOf(e)].icon, 'sm')}</span>
      <div class="grow"><div class="t">${esc(e.description)}</div>
        <div class="m"><span class="chip"><span class="dot" style="--c:${S.colors[from]}"></span>${e.fromBucketId ? esc(nameOf(from)) : 'own goal'}</span>${icon('arrowRight', 'sm')}<span class="chip"><span class="dot" style="--c:${S.colors[e.bucketId]}"></span>${esc(nameOf(e.bucketId))}</span>
        <span class="faint">${e.createdBy ? `asked by ${esc(e.createdBy.split('@')[0])} · ` : ''}${ago(e.updatedAt || e.createdAt)}</span></div></div>
      ${stateBadge(e)}<span class="actions">${stepButtons(e, true)}</span></div>`;
  };
  return `<div class="page-head"><div class="grow"><h1>Waiting on me</h1><div class="sub">For ${esc(listWords([...mine].map(nameOf)))}. <button class="link" data-act="my-buckets">Change</button></div></div></div>
    <div class="page-body" data-scroll="waiting" style="max-width:1100px">
      <div class="section-label">Delivered to you, check and accept <span class="n">${w.accept.length}</span></div>
      ${w.accept.map(row).join('') || '<div class="faint pad">Nothing to check.</div>'}
      <div class="section-label">Expected from you <span class="n">${w.deliver.length}</span></div>
      ${w.deliver.map(row).join('') || '<div class="faint pad">Nothing requested.</div>'}
    </div>`;
}

/** Buttons that move an expectation along, for whoever is looking. */
function stepButtons(e, small = false) {
  const st = stateOf(e);
  const sm = small ? 'sm' : '';
  const b = (step, label, kind = '', ic = '') => `<button class="btn ${sm} ${kind}" data-act="exp-step" data-step="${step}" data-id="${e.id}">${ic ? icon(ic, 'sm') : ''}${label}</button>`;
  if (st === 'pending') return `${b('start', 'Start')}${b('deliver', 'Deliver…', 'primary', 'flag')}`;
  if (st === 'working') return b('deliver', 'Deliver…', 'primary', 'flag');
  if (st === 'blocked') return b('start', 'Unblock', '', 'refresh');
  if (st === 'delivered') return `${b('reopen', 'Send back', 'ghost')}${b('accept', 'Accept', 'primary', 'check')}`;
  return '';
}

// ---------------- pipeline ----------------

function pipelineView() {
  const b = S.board;
  const active = b.pebbles.filter((p) => p.status === 'active');
  const delivered = b.expectations.filter((e) => e.delivered).length;
  const uncommitted = b.buckets.reduce((n, x) => n + x.changes.added + x.changes.modified + x.changes.deleted, 0);
  const stats = `<div class="stats">
    <div class="stat"><div class="k">${icon('pebble', 'sm')}Open requests</div><div class="v">${active.length}</div></div>
    <div class="stat"><div class="k">${icon('checkCircle', 'sm')}Expectations delivered</div><div class="v">${delivered}<small>of ${b.expectations.length}</small></div></div>
    <div class="stat"><div class="k">${icon('changes', 'sm')}Uncommitted files</div><div class="v">${uncommitted}</div></div>
    <div class="stat"><div class="k">${icon('lock', 'sm')}Locked files</div><div class="v">${b.locks.length}<small>${b.locks.filter((l) => l.mine).length} yours</small></div></div>
  </div>`;
  const cols = S.order.map((id, i) => stageColumn(bucketById(id), i)).join(`<div class="flow-arrow">${icon('chevronRight')}</div>`);
  return `<div class="page-head"><div class="grow"><h1>Board</h1><div class="sub">Each bucket is a stage. Requests flow downstream to the stage that has to deliver them.</div></div>
      <button class="btn primary" data-act="new-expectation">${icon('plus', 'sm')}New expectation</button></div>
    <div class="map-toolbar">${viewSwitch()}</div>
    <div class="page-body" data-scroll="pipeline" style="display:flex;flex-direction:column">${stats}
      ${b.buckets.length ? `<div class="board" data-scroll="board">${cols}</div>` : `<div class="empty">${icon('bucket')}<div class="big">No buckets in this repository</div><div>Create one with <span class="mono">buckets create &lt;name&gt;</span>.</div></div>`}
    </div>`;
}

function stageColumn(bk, i) {
  const b = S.board;
  const mine = b.pebbles.filter((p) => p.currentBucketId === bk.id);
  const todo = mine.filter((p) => p.status === 'active');
  const done = mine.filter((p) => p.status !== 'active');
  const waits = b.expectations.filter((e) => e.bucketId === bk.id);
  const locks = b.locks.filter((l) => l.bucketId === bk.id);
  const n = bk.changes.added + bk.changes.modified + bk.changes.deleted;
  const met = waits.filter((e) => e.delivered).length;
  const picked = todo.filter((p) => S.pebbles.has(p.id)).length;
  const showDone = S.showDone.has(bk.id);
  const ticket = (p) => {
    const target = p.originBucketId !== p.currentBucketId ? `<span class="chip"><span class="dot" style="--c:${S.colors[p.originBucketId]}"></span>for ${esc(nameOf(p.originBucketId))}</span>` : '<span class="chip">own goal</span>';
    const isDone = p.status !== 'active';
    return `<div class="ticket ${S.pebbles.has(p.id) ? 'selected' : ''} ${isDone ? 'done' : ''}">
      ${isDone ? `<span class="faint" style="margin-top:1px">${icon('checkCircle')}</span>` : `<button class="check ${S.pebbles.has(p.id) ? 'on' : ''}" data-act="pick-pebble" data-id="${p.id}" title="Select">${icon('check')}</button>`}
      <div class="grow"><div class="desc">${esc(p.description)}</div><div class="meta">${target}<span>${ago(p.createdAt)}</span></div></div>
    </div>`;
  };
  return `<section class="stage" style="--c:${S.colors[bk.id]}">
    <div class="stage-head" data-act="open-bucket" data-id="${bk.id}">
      <div class="row"><span class="stage-index">STAGE ${String(i + 1).padStart(2, '0')}</span><span class="grow"></span>
        ${waits.length ? `<div class="ring" style="--p:${Math.round((met / waits.length) * 100)}" title="${met} of ${waits.length} expectations delivered"><span>${met}/${waits.length}</span></div>` : ''}</div>
      <div class="stage-name">${esc(bk.name)}</div>
      <div class="stage-meta">
        ${n ? `<span class="pill modified">${n} uncommitted</span>` : '<span class="pill plain">Clean</span>'}
        ${locks.length ? `<span class="pill lock">${icon('lock', 'sm')}${locks.length}</span>` : ''}
        <span class="pill plain">${bk.fileCount} files</span>
      </div>
      <div class="stage-last">${bk.lastCommit ? `${icon('history', 'sm')}<span class="msg ellipsis grow">${esc(bk.lastCommit.message)}</span><span>${ago(bk.lastCommit.createdAt)}</span>` : '<span>No commits yet</span>'}</div>
    </div>
    <div class="stage-body">
      <div class="stage-section">
        <h4>To deliver <span class="n">${todo.length}</span>
          ${todo.length ? `<button class="btn sm ${picked ? 'primary' : ''}" data-act="finalize" data-id="${bk.id}" title="Mark the selected requests as delivered (finalize)">${icon('flag', 'sm')}${picked ? `Finalize ${picked}` : 'Finalize all'}</button>` : ''}</h4>
        ${todo.map(ticket).join('') || '<div class="faint" style="padding:2px 4px 4px">Nothing requested</div>'}
        ${done.length ? `<button class="toggle-done" data-act="toggle-done" data-id="${bk.id}">${icon(showDone ? 'chevronDown' : 'chevronRight', 'sm')}${done.length} delivered</button>${showDone ? done.map(ticket).join('') : ''}` : ''}
      </div>
      <div class="stage-section">
        <h4>Waiting on <span class="n">${waits.length}</span><button class="btn sm ghost" data-act="new-expectation" data-id="${bk.id}" title="Add an expectation to ${esc(bk.name)}">${icon('plus', 'sm')}</button></h4>
        ${waits.map((e) => `<div class="wait">
            <span class="state" style="color:${e.delivered ? 'var(--new)' : 'var(--accent)'}">${icon(e.delivered ? 'checkCircle' : 'clock')}</span>
            <div class="grow"><div class="${e.delivered ? 'muted' : ''}">${esc(e.description)}</div>
              <div class="meta row" style="margin-top:5px;font-size:12px;color:var(--muted)">${e.fromBucketId ? `<span class="chip"><span class="dot" style="--c:${S.colors[e.fromBucketId]}"></span>from ${esc(nameOf(e.fromBucketId))}</span>` : '<span class="chip">own goal</span>'}
              ${stateBadge(e)}</div></div>
          </div>`).join('') || '<div class="faint" style="padding:2px 4px 4px">Not waiting on anything</div>'}
      </div>
    </div>
    <div class="stage-foot">
      <button class="btn sm grow" data-act="open-bucket" data-id="${bk.id}" data-tab="changes">${icon('changes', 'sm')}Changes${n ? ` (${n})` : ''}</button>
      <button class="btn sm" data-act="open-bucket" data-id="${bk.id}" data-tab="history">${icon('history', 'sm')}History</button>
      <button class="btn sm icon" data-act="open-folder" data-id="${bk.id}" title="Open folder">${icon('folder', 'sm')}</button>
    </div>
  </section>`;
}

async function newExpectation(holderId, fromId = null) {
  const buckets = S.order.map(bucketById);
  if (!buckets.length) return;
  const consumers = fromId ? S.board.expectations.filter((e) => e.fromBucketId === fromId).map((e) => e.bucketId) : [];
  const holder = holderId || consumers[0] || (fromId ? buckets.find((b) => b.id !== fromId && S.model.rank.get(b.id) > S.model.rank.get(fromId))?.id : null) || buckets[buckets.length - 1].id;
  const opts = (sel, extra = '') => extra + buckets.map((b) => `<option value="${b.id}" ${b.id === sel ? 'selected' : ''}>${esc(b.name)}${S.model.isHolder(b.id) ? ' (holds buckets)' : ''}</option>`).join('');
  const upstream = fromId || S.board.expectations.find((e) => e.bucketId === holder && e.fromBucketId)?.fromBucketId
    || buckets[Math.max(0, buckets.findIndex((b) => b.id === holder) - 1)]?.id;
  const result = await modal({
    title: 'New expectation',
    subtitle: 'Say what one stage needs from another. It shows up as a request in the stage that has to deliver it.',
    body: `<div class="flow-pick">
        <div class="field"><label>Delivered by</label><select class="input" name="from">${opts(upstream === holder ? '' : upstream, '<option value="">The same stage (own goal)</option>')}</select></div>
        <div class="arrow">${icon('arrowRight')}</div>
        <div class="field"><label>Needed by</label><select class="input" name="holder">${opts(holder)}</select></div>
      </div>
      <div class="field"><label>What is expected</label>
        <textarea class="input" name="desc" rows="3" placeholder="e.g. Brick set tiling at 2 m, with a dark variant" autofocus></textarea>
        <div class="hint">Be specific about the finish line. Ctrl+Enter to add.</div></div>`,
    actions: [
      { label: 'Cancel', kind: 'ghost', value: 'cancel' },
      {
        label: 'Add expectation', kind: 'primary',
        value: (m) => {
          const desc = m.querySelector('[name=desc]').value.trim();
          if (!desc) { m.querySelector('[name=desc]').focus(); return false; }
          return { desc, holder: m.querySelector('[name=holder]').value, from: m.querySelector('[name=from]').value || null };
        },
      },
    ],
  });
  if (!result || result === 'cancel') return;
  await act({ type: 'expect', bucketId: result.holder, fromBucketId: result.from === result.holder ? null : result.from, description: result.desc },
    `Expectation added to ${nameOf(result.holder)}`);
}

async function finalize(bucketId) {
  const todo = S.board.pebbles.filter((p) => p.currentBucketId === bucketId && p.status === 'active');
  const picked = todo.filter((p) => S.pebbles.has(p.id));
  const list = picked.length ? picked : todo;
  const ok = await confirmBox(
    picked.length ? `Finalize ${picked.length} request${picked.length === 1 ? '' : 's'}?` : `Finalize all ${todo.length} requests in ${nameOf(bucketId)}?`,
    `<div style="margin-top:8px;display:grid;gap:4px">${list.map((p) => `<div class="row">${icon('flag', 'sm')}<span>${esc(p.description)}</span></div>`).join('')}</div>
     <div style="margin-top:10px">Make sure the work is committed first. Finalizing marks these requests as delivered.</div>`,
    'Finalize',
  );
  if (!ok) return;
  const res = await act({ type: 'finalize', bucketId, pebbleIds: picked.map((p) => p.id) },
    (r) => `Delivered ${r?.resolved?.length ?? list.length} request${(r?.resolved?.length ?? list.length) === 1 ? '' : 's'}`);
  if (res) picked.forEach((p) => S.pebbles.delete(p.id));
}

// ---------------- bucket ----------------

function bucketView() {
  const bk = bucketById(S.bucketId);
  if (!bk) return '';
  const m = S.model;
  const files = S.files?.files ?? [];
  const changed = files.filter((f) => f.status !== 'committed');
  const tab = (id, ic, label, n) => `<button class="tab ${S.tab === id ? 'on' : ''}" data-act="tab" data-tab="${id}">${icon(ic, 'sm')}${label}${n != null ? `<span class="n">${n}</span>` : ''}</button>`;
  let body = `<div class="loading"><div class="spinner"></div>Scanning files…</div>`;
  if (S.tab === 'overview') body = overviewTab(bk);
  else if (S.files) body = S.tab === 'files' ? filesTab(files) : S.tab === 'history' ? historyTab() : changesTab(changed);
  const holders = m.directHolders(bk.id);
  const inside = `<div class="member-of"><span class="faint">In</span>
    ${holders.map((h) => `<span class="mchip" style="--c:${S.colors[h]}"><button class="lnk" data-act="open-bucket" data-id="${h}"><span class="dot" style="--c:${S.colors[h]}"></span>${esc(nameOf(h))}</button><button class="x" data-act="leave-holder" data-holder="${h}" title="Take ${esc(bk.name)} out of ${esc(nameOf(h))}">${icon('x', 'sm')}</button></span>`).join('') || '<span class="faint">no other bucket (top level)</span>'}
    <button class="mchip add" data-act="join-holder">${icon('plus', 'sm')}Add to a bucket</button></div>`;
  const myLocks = S.board.locks.filter((l) => l.bucketId === bk.id && l.mine).length;
  return `<div class="page-head bucket-head">
      <div class="grow">
        <div class="row"><span class="dot big" style="--c:${S.colors[bk.id]}"></span><h1>${esc(bk.name)}</h1><span class="mono faint">${esc(S.status.repo.name)}/${esc(bk.path)}</span>${bk.kind ? `<span class="pill plain">${esc(bk.kind)}</span>` : ''}</div>
        ${inside}
      </div>
      <button class="btn" data-act="open-folder" data-id="${bk.id}">${icon('folder', 'sm')}Open folder</button>
      <button class="btn" data-act="tab" data-tab="files" title="Lock files so nobody else can commit them">${icon('lock', 'sm')}${myLocks ? `Locks (${myLocks} mine)` : 'Lock files'}</button>
      <button class="btn ${changed.length ? 'primary' : ''}" data-act="tab" data-tab="changes" ${S.files && !changed.length ? 'disabled' : ''}>${icon('check', 'sm')}Commit${changed.length ? ` ${changed.length}` : ''}</button>
      <button class="btn icon" data-act="bucket-menu" title="More">${icon('more')}</button>
    </div>
    <nav class="tabs">${tab('overview', 'map', 'Overview')}${tab('changes', 'changes', 'Changes', S.files ? changed.length : null)}${tab('files', 'folder', 'Files', S.files ? files.filter((f) => f.status !== 'deleted').length : null)}${tab('history', 'history', 'History', S.history?.length ?? null)}</nav>
    ${body}`;
}

// ---------------- bucket overview ----------------

function overviewTab(bk) {
  const b = S.board;
  const m = S.model;
  const order = ['delivered', 'working', 'blocked', 'pending', 'met'];
  const sortSt = (a, c) => order.indexOf(stateOf(a)) - order.indexOf(stateOf(c));
  const fromMe = b.expectations.filter((e) => (e.fromBucketId || e.bucketId) === bk.id).sort(sortSt);
  const waits = b.expectations.filter((e) => e.bucketId === bk.id && e.fromBucketId && e.fromBucketId !== bk.id).sort(sortSt);
  const locks = b.locks.filter((l) => l.bucketId === bk.id);
  const name = esc(bk.name);
  const out = `<div class="section-label">Expected from ${name} <span class="n">${fromMe.length}</span><span class="grow"></span>
      <button class="btn sm ghost" data-act="new-expectation" data-from="${bk.id}">${icon('plus', 'sm')}New expectation</button></div>
    ${fromMe.map((e) => deliveryCard(e, bk)).join('') || `<div class="empty-box">Nobody is waiting on ${name} yet.</div>`}`;
  const inn = `<div class="section-label">${name} is waiting on <span class="n">${waits.length}</span><span class="grow"></span>
      <button class="btn sm ghost" data-act="new-expectation" data-id="${bk.id}">${icon('plus', 'sm')}Ask for something</button></div>
    ${waits.map((e) => `<div class="wait-line ${stateOf(e)}">
        <span class="state-ico ${stateOf(e)}">${icon(STATE[stateOf(e)].icon, 'sm')}</span><span class="grow">${esc(e.description)}${e.note ? `<span class="faint"> · ${esc(e.note)}</span>` : ''}</span>
        <button class="chip lnk" data-act="open-bucket" data-id="${e.fromBucketId}"><span class="dot" style="--c:${S.colors[e.fromBucketId]}"></span>${esc(nameOf(e.fromBucketId))}</button>
        ${stateOf(e) === 'delivered' && e.deliveredFiles?.length ? `<button class="btn sm ghost" data-act="compare-delivery" data-id="${e.id}">${icon('sidebyside', 'sm')}View</button>` : ''}
        ${stateOf(e) === 'delivered' ? stepButtons(e, true) : stateBadge(e)}
      </div>`).join('') || `<div class="empty-box">${name} is not waiting on anyone.</div>`}`;
  return `<div class="overview" data-scroll="overview">
    <div class="ov-main">${out}${inn}</div>
    <div class="ov-side">
      ${whereItSits(bk)}
      <div class="section-label">Locks on ${name} files <span class="n">${locks.length}</span><span class="grow"></span>${locks.some((l) => l.mine) ? `<button class="btn sm ghost" data-act="unlock-mine">${icon('unlock', 'sm')}Unlock mine</button>` : ''}</div>
      <div class="side-box">${locks.map((l) => `<div class="lock-line">${icon('lock', 'sm')}<div class="grow"><div class="ellipsis">${esc(l.path.split('/').pop())}</div><div class="faint">locked ${ago(l.createdAt)}</div></div><span class="row">${avatar(l.owner)}<span class="muted">${l.mine ? 'you' : esc(l.owner.split('@')[0])}</span></span></div>`).join('') || '<div class="faint pad">No locked files.</div>'}</div>
      <div class="side-box hint">${icon('box', 'sm')}<span>Files are stored in the buckets object store${S.status.repo.remote ? ` and pushed to <span class="mono">${esc(shortPath(S.status.repo.remote))}</span>` : ''}. buckets keeps the pipeline: who asked, who delivers, which commit.</span></div>
    </div>
  </div>`;
}

function deliveryCard(e, bk) {
  const st = stateOf(e);
  const own = !e.fromBucketId || e.fromBucketId === e.bucketId;
  const i = stepIndex(e);
  const steps = ['Asked', 'Working', 'Delivered', 'Accepted'].map((label, k) => {
    const cls = st === 'blocked' && k === 1 ? 'blocked' : k < i || st === 'met' ? 'done' : k === i ? 'now' : '';
    return `<span class="step ${cls}"><i>${k < i || st === 'met' ? icon('check', 'sm') : ''}</i>${st === 'blocked' && k === 1 ? 'Blocked' : label}</span>`;
  }).join('<span class="bar"></span>');
  const files = e.deliveredFiles || [];
  const thumbs = files.length ? `<div class="thumbs">${files.map((f) => `<figure><div class="tile" data-thumb="${esc(`${bk.id}|${f}|${e.deliveredCommitId || ''}`)}" style="--k:${kindColor(f)}">${thumbImg(bk.id, f, e.deliveredCommitId)}</div><figcaption class="ellipsis" title="${esc(f)}">${esc(f.split('/').pop().replace(/\.[^.]+$/, ''))}</figcaption></figure>`).join('')}</div>` : '';
  const myLock = S.board.locks.filter((l) => l.bucketId === bk.id && l.mine);
  let info = '';
  if (st === 'delivered') info = `<div class="info ok">${icon('info', 'sm')}${esc(nameOf(e.bucketId))} was told. It becomes Met when someone in ${esc(nameOf(e.bucketId))} accepts it.</div>`;
  else if (st === 'blocked') info = `<div class="info bad">${icon('alert', 'sm')}${esc(e.note || 'Blocked')}</div>`;
  else if (st === 'working' && myLock.length) info = `<div class="info lock">${icon('lock', 'sm')}You hold the lock on ${esc(myLock.map((l) => l.path.split('/').pop()).join(', '))}.</div>`;
  else if (e.note) info = `<div class="info">${icon('info', 'sm')}Sent back: ${esc(e.note)}</div>`;
  if (st === 'met') info = `<div class="info ok">${icon('checkCircle', 'sm')}${own ? 'Done.' : `Accepted${e.acceptedBy ? ` by ${esc(e.acceptedBy.split('@')[0])}` : ''}.`}</div>`;
  const pinned = e.deliveredCommitId ? `Pinned to commit <span class="mono">${e.deliveredCommitId.slice(0, 7)}</span>` : `${bk.lastCommit ? `Latest commit <span class="mono">${bk.lastCommit.id.slice(0, 7)}</span>` : 'Nothing committed yet'}`;
  const actions = [];
  if (st === 'delivered' || st === 'met') {
    if (files.length) actions.push(`<button class="btn sm" data-act="compare-delivery" data-id="${e.id}">${icon('sidebyside', 'sm')}Compare with last delivery</button>`);
    if (st === 'delivered') actions.push(`<button class="btn sm ghost" data-act="exp-step" data-step="reopen" data-id="${e.id}">${icon('undo', 'sm')}Withdraw</button>`);
  } else {
    actions.push(`<button class="btn sm icon ghost" data-act="exp-more" data-id="${e.id}" title="More">${icon('more', 'sm')}</button>`);
    actions.push(stepButtons(e, true));
  }
  return `<div class="dcard ${st}">
    <div class="row"><h3 class="grow">${esc(e.description)}</h3>${stateBadge(e)}</div>
    <div class="meta">${own ? 'own goal' : `for <button class="chip lnk" data-act="open-bucket" data-id="${e.bucketId}"><span class="dot" style="--c:${S.colors[e.bucketId]}"></span>${esc(nameOf(e.bucketId))}</button>`} <span class="faint">· asked ${ago(e.createdAt)}${e.createdBy ? ` by ${esc(e.createdBy.split('@')[0])}` : ''}</span></div>
    <div class="stepper ${st}">${steps}</div>
    ${thumbs}${info}
    <div class="row foot"><span class="faint grow">${pinned}${e.deliveredBy ? ` · delivered by ${esc(e.deliveredBy.split('@')[0])} ${ago(e.deliveredAt)}` : ''}</span>${actions.join('')}</div>
  </div>`;
}

function thumbImg(bucketId, path, commitId) {
  const key = `${bucketId}|${path}|${commitId || ''}`;
  const url = S.thumbs.get(key);
  return url ? `<img src="${url}" alt="">` : `<span class="ext">${esc((path.split('.').pop() || '').toUpperCase())}</span>`;
}

/** The holders of a bucket drawn as a small diagram: they all meet in it. */
function whereItSits(bk) {
  const m = S.model;
  const holders = m.directHolders(bk.id);
  const name = esc(bk.name);
  const holds = m.isHolder(bk.id) ? [...m.members.get(bk.id)] : [];
  const holdsBox = holds.length ? `<div class="section-label">${name} holds <span class="n">${holds.length}</span></div>
    <div class="side-box holds">${holds.map((id) => `<button class="chip lnk" data-act="open-bucket" data-id="${id}"><span class="dot" style="--c:${S.colors[id]}"></span>${esc(nameOf(id))}</button>`).join('')}</div>` : '';
  if (!holders.length) {
    return `<div class="section-label">Where ${name} sits</div><div class="side-box"><div class="faint pad">Top level: not in any other bucket.</div>
      <button class="btn sm" data-act="join-holder">${icon('plus', 'sm')}Add to a bucket</button></div>${holdsBox}`;
  }
  const W = 360; const n = holders.length; const bw = Math.min(104, (W - 16 - (n - 1) * 8) / n);
  const xs = holders.map((_, i) => 8 + i * (bw + 8) + (W - 16 - n * bw - (n - 1) * 8) / 2);
  const boxes = holders.map((h, i) => {
    const s = holderStats(h, m, S.board);
    const sib = [...m.members.get(h)].filter((x) => x !== bk.id);
    return `<button class="hbox" style="left:${xs[i]}px;width:${bw}px;--c:${S.colors[h]}" data-act="open-bucket" data-id="${h}"><b class="ellipsis"><span class="dot" style="--c:${S.colors[h]}"></span>${esc(nameOf(h))}</b><span>${s.done}/${s.total} delivered</span></button>
      ${sib.length ? `<span class="also" style="left:${xs[i]}px;width:${bw + 10}px;top:${78 + (i % 2) * 16}px"><span class="dot" style="--c:${S.colors[h]}"></span>also: ${esc(sib.map(nameOf).slice(0, 2).join(', '))}${sib.length > 2 ? '…' : ''}</span>` : ''}`;
  }).join('');
  const lines = holders.map((h, i) => `<path d="M${xs[i] + bw / 2},56 C${xs[i] + bw / 2},120 ${W / 2},100 ${W / 2},148" stroke="${S.colors[h]}" fill="none" stroke-width="1.6"/>`).join('');
  return `<div class="section-label">Where ${name} sits <span class="n">${holders.length} bucket${holders.length === 1 ? '' : 's'}</span></div>
    <div class="side-box sits"><div class="sits-art"><svg width="${W}" height="190">${lines}</svg>${boxes}
      <div class="me-box" style="left:${W / 2 - 52}px"><span class="dot" style="--c:${S.colors[bk.id]}"></span>${name}</div></div>
      <div class="faint">${holders.length > 1 ? `Delivering here moves ${holders.length === 2 ? 'both' : `all ${holders.length}`} buckets forward.` : `Delivering here moves ${esc(nameOf(holders[0]))} forward.`}</div></div>${holdsBox}`;
}

function fileRow(f, { check = false, actions = true, sizeCol = true } = {}) {
  const [dir, name] = splitPath(f.path);
  const lock = f.lock ? `<span class="pill lock" title="Locked by ${esc(f.lock.owner)} ${ago(f.lock.createdAt)}">${icon('lock', 'sm')}${f.lock.mine ? 'You' : esc(f.lock.owner.split('@')[0])}</span>` : '';
  const lockBtn = !actions ? '' : f.lock
    ? `<button class="btn sm icon ghost" data-act="unlock" data-path="${esc(f.path)}" title="${f.lock.mine ? 'Unlock' : `Break ${esc(f.lock.owner)}'s lock`}">${icon('unlock', 'sm')}</button>`
    : (f.status !== 'deleted' ? `<button class="btn sm icon ghost" data-act="lock" data-path="${esc(f.path)}" title="Lock so nobody else can commit it">${icon('lock', 'sm')}</button>` : '');
  return `<div class="list-item ${S.selected === f.path ? 'on' : ''}" data-act="select-file" data-path="${esc(f.path)}">
    ${check ? `<button class="check ${S.checked.has(f.path) ? 'on' : ''}" data-act="check-file" data-path="${esc(f.path)}">${icon('check')}</button>` : ''}
    ${f.status !== 'committed' ? statusGlyph(f.status) : `<span style="color:${kindColor(f.path)}">${icon(kindIcon(f.path), 'sm')}</span>`}
    <div class="name"><div class="file ellipsis" title="${esc(f.path)}">${esc(name)}</div>${dir ? `<div class="dir ellipsis">${esc(dir)}</div>` : ''}</div>
    ${lock}${sizeCol && f.size != null ? `<span class="size">${bytes(f.size)}</span>` : ''}
    <span class="actions">${lockBtn}</span>
  </div>`;
}

function matches(path) {
  return !S.filter || path.toLowerCase().includes(S.filter.toLowerCase());
}

function changesTab(changed) {
  const list = changed.filter((f) => matches(f.path));
  const blocked = changed.filter((f) => f.lock && !f.lock.mine);
  const groups = [['modified', 'Modified'], ['new', 'New'], ['deleted', 'Deleted']]
    .map(([s, label]) => {
      const g = list.filter((f) => f.status === s);
      return g.length ? `<div class="group-label">${label} <span class="muted">${g.length}</span></div>${g.map((f) => fileRow(f)).join('')}` : '';
    }).join('');
  const draft = S.draft[S.bucketId] || '';
  if (!S.selected && list.length) S.selected = list.find((f) => f.status === 'modified')?.path || list[0].path;
  return `<div class="split">
    <div class="pane">
      <div class="pane-head"><div class="search grow">${icon('search', 'sm')}<input class="input" data-act="filter" placeholder="Filter changes" value="${esc(S.filter)}"></div></div>
      <div class="pane-body" data-scroll="changes">${groups || `<div class="empty">${icon('checkCircle')}<div class="big">Working copy is clean</div><div>Everything matches the latest commit.</div></div>`}</div>
      ${changed.length ? `<div class="composer">
        ${blocked.length ? `<div class="warn">${icon('lock', 'sm')}<div>${blocked.length} changed file${blocked.length === 1 ? ' is' : 's are'} locked by someone else, so the commit will be refused: ${blocked.map((f) => esc(f.path.split('/').pop())).join(', ')}.</div></div>` : ''}
        <textarea class="input" id="commit-msg" data-act="draft" rows="2" placeholder="Describe what changed">${esc(draft)}</textarea>
        <div class="row"><span class="muted grow" style="font-size:12px">Commits all ${changed.length} change${changed.length === 1 ? '' : 's'} in this bucket</span>
          <button class="btn primary" data-act="commit" ${draft.trim() ? '' : 'disabled'}>${icon('check', 'sm')}Commit<span class="kbd">Ctrl ↵</span></button></div>
      </div>` : ''}
    </div>
    <div class="pane" id="viewer" data-key="${viewerKey()}">${S.selected ? '' : `<div class="empty" style="height:100%">${icon('eye')}<div class="big">Select a file to compare</div></div>`}</div>
  </div>`;
}

function filesTab(files) {
  const live = files.filter((f) => f.status !== 'deleted');
  const filters = { all: () => true, locked: (f) => f.lock, mine: (f) => f.lock?.mine, images: (f) => fileKind(f.path) === 'image', scenes: (f) => ['blender', 'houdini', 'unreal', 'substance'].includes(fileKind(f.path)) };
  const list = live.filter((f) => matches(f.path) && filters[S.fileFilter](f));
  let lastDir = null; let rows = '';
  for (const f of list) {
    const [dir] = splitPath(f.path);
    if (dir !== lastDir) { rows += `<div class="folder-label">${icon('folder', 'sm')}${esc(dir || '/')}</div>`; lastDir = dir; }
    rows += fileRow(f, { check: true });
  }
  const checked = [...S.checked].filter((p) => live.some((f) => f.path === p));
  const checkedFiles = live.filter((f) => S.checked.has(f.path));
  const canLock = checkedFiles.some((f) => !f.lock);
  const canUnlock = checkedFiles.some((f) => f.lock);
  return `<div class="split">
    <div class="pane">
      <div class="pane-head" style="flex-wrap:wrap">
        <div class="search grow">${icon('search', 'sm')}<input class="input" data-act="filter" placeholder="Filter files" value="${esc(S.filter)}"></div>
        <div class="seg">${[['all', 'All'], ['scenes', 'Scenes'], ['images', 'Images'], ['locked', 'Locked'], ['mine', 'Mine']].map(([k, t]) => `<button class="${S.fileFilter === k ? 'on' : ''}" data-act="file-filter" data-f="${k}">${t}</button>`).join('')}</div>
      </div>
      ${checked.length ? `<div class="pane-head" style="background:var(--surface-2);min-height:44px">
        <span class="grow">${checked.length} selected</span>
        <button class="btn sm" data-act="lock-checked" ${canLock ? '' : 'disabled'}>${icon('lock', 'sm')}Lock</button>
        <button class="btn sm" data-act="unlock-checked" ${canUnlock ? '' : 'disabled'}>${icon('unlock', 'sm')}Unlock</button>
        <button class="btn sm ghost" data-act="clear-checked">Clear</button></div>` : ''}
      <div class="pane-body" data-scroll="files">${rows || `<div class="empty">${icon('search')}<div class="big">No files match</div></div>`}</div>
    </div>
    <div class="pane" id="viewer" data-key="${viewerKey()}">${S.selected ? '' : `<div class="empty" style="height:100%">${icon('image')}<div class="big">Select a file to preview</div><div>Tick files to lock or unlock several at once.</div></div>`}</div>
  </div>`;
}

function historyTab() {
  const h = S.history || [];
  if (!h.length) return `<div class="empty" style="flex:1">${icon('history')}<div class="big">No commits yet</div></div>`;
  if (!S.commitId) S.commitId = h[0].id;
  const commits = h.map((c, i) => `<div class="commit-item ${S.commitId === c.id ? 'on' : ''}" data-act="select-commit" data-id="${c.id}">
      <div class="msg">${esc(c.message)}</div>
      <div class="meta"><span>${ago(c.createdAt)}</span><span class="delta">${c.added ? `<span class="a">+${c.added}</span>` : ''}${c.modified ? `<span class="m">~${c.modified}</span>` : ''}${c.deleted ? `<span class="d">−${c.deleted}</span>` : ''}</span>
      <span class="grow"></span>${i === 0 ? '<span class="pill plain">Latest</span>' : ''}<span class="mono faint">${c.id.slice(0, 8)}</span></div>
    </div>`).join('');
  const changes = S.commitChanges;
  const commit = h.find((c) => c.id === S.commitId);
  const list = changes == null ? `<div class="loading"><div class="spinner"></div></div>`
    : changes.length ? changes.map((c) => fileRow({ path: c.path, status: c.status, size: null }, { actions: false, sizeCol: false })).join('')
      : `<div class="empty">No file changes in this commit</div>`;
  if (changes?.length && (!S.selected || !changes.some((c) => c.path === S.selected))) S.selected = changes[0].path;
  return `<div class="split three">
    <div class="pane"><div class="pane-body" data-scroll="commits">${commits}</div></div>
    <div class="pane">
      <div class="pane-head" style="display:block">
        <div style="font-weight:600">${esc(commit?.message || '')}</div>
        <div class="muted" style="font-size:12px;margin-top:3px">${commit ? `${new Date(commit.createdAt).toLocaleString()} · ${commit.files} files in snapshot` : ''}</div>
      </div>
      <div class="pane-body" data-scroll="commit-files">${list}</div>
    </div>
    <div class="pane" id="viewer" data-key="${viewerKey()}"></div>
  </div>`;
}

function viewerKey() {
  if (S.view !== 'bucket' || !S.selected) return '';
  if (S.tab === 'history') {
    const c = S.commitChanges?.find((x) => x.path === S.selected);
    return c ? `h:${S.commitId}:${c.path}` : '';
  }
  const f = S.files?.files.find((x) => x.path === S.selected);
  return f ? `${S.tab}:${f.path}:${f.hash}:${f.committedHash}:${f.status}:${f.lock?.owner ?? ''}` : '';
}

function mountViewer(host) {
  if (!S.selected) return;
  const bucketId = S.bucketId;
  const short = (h) => (h ? h.slice(0, 8) : '');
  if (S.tab === 'history') {
    const c = S.commitChanges?.find((x) => x.path === S.selected);
    if (!c) return;
    const idx = S.history.findIndex((x) => x.id === S.commitId);
    const prev = S.history[idx + 1];
    const restore = c.hash ? `<button class="btn sm" data-v="restore" title="Put this version back in the working folder">${icon('undo', 'sm')}Restore this version</button>` : '';
    showFile(host, {
      bucketId, path: c.path, status: c.status,
      left: c.previousHash ? { source: object(c.previousHash), label: 'Before', sub: prev ? prev.id.slice(0, 8) : short(c.previousHash) } : null,
      right: c.hash ? { source: object(c.hash), label: 'This commit', sub: S.commitId.slice(0, 8) } : null,
      actions: restore,
    }).then(() => {
      host.querySelector('[data-v="restore"]')?.addEventListener('click', async () => {
        const ok = await confirmBox('Restore this version?', `<span class="mono">${esc(c.path)}</span> in your working folder will be replaced by the version from “${esc(S.history[idx].message)}”. Uncommitted edits to it are lost.`, 'Restore', true);
        if (ok) await act({ type: 'revert', bucketId, path: c.path, commitId: S.commitId }, `Restored ${c.path.split('/').pop()}`);
      });
    });
    return;
  }
  const f = S.files?.files.find((x) => x.path === S.selected);
  if (!f) return;
  const latest = S.history?.[0];
  const committed = f.committedHash ? { source: object(f.committedHash), label: 'Committed', sub: latest ? latest.id.slice(0, 8) : '' } : null;
  const work = f.status !== 'deleted' ? { source: working, label: 'Working copy' } : null;
  const lockBtn = f.lock
    ? `<button class="btn sm" data-v="unlock">${icon('unlock', 'sm')}${f.lock.mine ? 'Unlock' : 'Break lock'}</button>`
    : (f.status !== 'deleted' ? `<button class="btn sm" data-v="lock">${icon('lock', 'sm')}Lock</button>` : '');
  const discard = f.status === 'modified' || f.status === 'deleted' ? `<button class="btn sm ghost" data-v="discard" title="Throw away the local change and go back to the committed version">${icon('undo', 'sm')}Discard</button>` : '';
  const lockNote = f.lock ? `<span class="pill lock" title="since ${new Date(f.lock.createdAt).toLocaleString()}">${icon('lock', 'sm')}${f.lock.mine ? 'Locked by you' : `Locked by ${esc(f.lock.owner)}`}</span>` : '';
  const isChange = S.tab === 'changes';
  showFile(host, {
    bucketId, path: f.path, status: isChange ? f.status : null,
    left: isChange ? committed : null,
    right: isChange ? work : (work || committed),
    actions: `${lockNote}${isChange ? discard : ''}${lockBtn}`,
  }).then(() => {
    host.querySelector('[data-v="lock"]')?.addEventListener('click', () => lockFiles([f.path]));
    host.querySelector('[data-v="unlock"]')?.addEventListener('click', () => unlockFiles([f.path]));
    host.querySelector('[data-v="discard"]')?.addEventListener('click', async () => {
      const ok = await confirmBox('Discard local changes?', `<span class="mono">${esc(f.path)}</span> goes back to the committed version. This cannot be undone.`, 'Discard', true);
      if (ok) await act({ type: 'revert', bucketId, path: f.path }, `Discarded changes to ${f.path.split('/').pop()}`);
    });
  });
}

async function lockFiles(paths) {
  const res = await act({ type: 'lock', bucketId: S.bucketId, paths }, (r) => lockSummary(r, 'Locked'));
  if (res) S.checked.clear();
}

async function unlockFiles(paths) {
  const files = S.files.files.filter((f) => paths.includes(f.path) && f.lock);
  const others = files.filter((f) => !f.lock.mine);
  if (others.length) {
    const ok = await confirmBox(
      `Break ${others.length === 1 ? 'a lock' : `${others.length} locks`} held by someone else?`,
      `${others.map((f) => `<div class="row" style="margin-top:6px">${avatar(f.lock.owner)}<span class="mono">${esc(f.path)}</span></div>`).join('')}<div style="margin-top:10px">They may be in the middle of editing. Their next commit of these files could overwrite yours.</div>`,
      'Break lock', true,
    );
    if (!ok) return;
  }
  const res = await act({ type: 'unlock', bucketId: S.bucketId, paths: files.map((f) => f.path), force: others.length > 0 }, (r) => lockSummary(r, 'Unlocked'));
  if (res) S.checked.clear();
}

function lockSummary(r, verb) {
  if (!Array.isArray(r)) return `${verb}`;
  const held = r.filter((x) => /held/i.test(x.status));
  const ok = r.length - held.length;
  return held.length ? `${verb} ${ok}. Already locked by others: ${held.map((h) => `${h.file} (${h.owner})`).join(', ')}` : `${verb} ${ok} file${ok === 1 ? '' : 's'}`;
}

async function commit() {
  // The user can switch bucket while the CLI runs, so keep the one committed.
  const bucketId = S.bucketId;
  const message = (S.draft[bucketId] || '').trim();
  if (!message) return;
  const res = await act({ type: 'commit', bucketId, message },
    (r) => (r && r.files != null ? `Committed ${r.new.length + r.modified.length + r.deleted.length} change(s) to ${nameOf(bucketId)}` : 'Committed'));
  if (res) {
    S.draft[bucketId] = '';
    if (S.bucketId === bucketId) S.selected = null;
    render();
  }
}

// ---------------- map interaction ----------------

async function loadMapFiles(force = false) {
  const ids = S.board.buckets.map((b) => b.id).filter((id) => force || !S.mapFiles[id]);
  const got = await Promise.all(ids.map((id) => api.files(id).then((f) => [id, f.files.filter((x) => x.status !== 'deleted')]).catch(() => [id, []])));
  for (const [id, files] of got) S.mapFiles[id] = files;
}

/** Manifests and thumbnails for the Files view. */
async function loadFilesNeeds() {
  const ctx = { board: S.board, selected: S.mapSel, mine: myBuckets(), files: S.mapFiles };
  const centre = pickCenter(S.model, S.board, S.mapSel, myBuckets());
  if (centre && !S.mapFiles[centre]) {
    S.mapFiles[centre] = (await api.files(centre).catch(() => ({ files: [] }))).files.filter((x) => x.status !== 'deleted');
  }
  const { man, th } = filesNeeds(S.model, ctx);
  await Promise.all(man.map(([b, c]) => manifestOf(b, c).catch(() => null)));
  const want = [...th];
  for (const [b, c, paths] of man) {
    if (!paths) continue;
    const mf = S.manifests.get(`${b}|${c}`) || [];
    for (const p of paths) { const h = mf.find((x) => x.path === p)?.hash; if (h && fileKind(p) === 'image') want.push([b, p, h, 'object']); }
  }
  await Promise.all(want.filter(([b, p, h]) => !S.thumbs.has(`${b}|${p}|${h}`)).map(async ([b, p, h, kind]) => {
    try {
      const pv = await api.preview(b, p, kind === 'object' ? object(h) : working);
      if (pv.dataUrl) S.thumbs.set(`${b}|${p}|${h}`, pv.dataUrl);
    } catch { /* placeholder stays */ }
  }));
}

async function setLevel(level, anchor = null) {
  const p = repoPrefs();
  if (!LEVELS.includes(level) || p.level === level) return;
  const canvas = document.getElementById('map-canvas');
  // Keep what is under the pointer (or the middle, or the selection) in view.
  const before = canvas ? centerOfInterest(canvas, anchor) : null;
  p.level = level; savePrefs();
  S.mapScale = null;
  if (level === 'files') await loadFilesNeeds();
  render();
  if (before) restoreInterest(before);
}

function stepLevel(d, anchor = null) {
  const i = LEVELS.indexOf(repoPrefs().level);
  const next = LEVELS[Math.max(0, Math.min(LEVELS.length - 1, i + d))];
  setLevel(next, anchor);
}

function centerOfInterest(canvas, anchor) {
  const id = S.mapSel || null;
  if (id) return { id };
  const r = canvas.getBoundingClientRect();
  const px = anchor ? anchor.x - r.left : r.width / 2;
  const py = anchor ? anchor.y - r.top : r.height / 2;
  // The card nearest to that point.
  let best = null; let dist = Infinity;
  canvas.querySelectorAll('.map-card[data-id], .holder-pill[data-id], .holder-card[data-id]').forEach((el) => {
    const b = el.getBoundingClientRect();
    const d = Math.hypot(b.left + b.width / 2 - r.left - px, b.top + b.height / 2 - r.top - py);
    if (d < dist) { dist = d; best = el.dataset.id; }
  });
  return best ? { id: best, px, py } : null;
}

function restoreInterest({ id, px, py }) {
  const canvas = document.getElementById('map-canvas');
  const el = canvas?.querySelector(`[data-id="${id}"]`);
  if (!el) return;
  const r = canvas.getBoundingClientRect(); const b = el.getBoundingClientRect();
  const tx = px ?? r.width / 2; const ty = py ?? r.height / 2;
  canvas.scrollLeft += b.left + b.width / 2 - r.left - tx;
  canvas.scrollTop += b.top + b.height / 2 - r.top - ty;
}

/** Scroll and pinch: zoom the drawing smoothly, and step to the next level of
 *  detail when it gets big (or small) enough. */
function wireMap() {
  const wrap = document.querySelector('.map-wrap');
  if (wrap && !wrap.dataset.wired && !document.getElementById('map-canvas')) {
    // Views without a zoomable drawing: Ctrl+scroll and pinch still step levels.
    wrap.dataset.wired = '1';
    let acc = 0;
    wrap.addEventListener('wheel', (e) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      acc += e.deltaY;
      clearTimeout(S.zoomTimer);
      S.zoomTimer = setTimeout(() => {
        if (Math.abs(acc) > 40) stepLevel(acc < 0 ? 1 : -1);
        acc = 0;
      }, 160);
    }, { passive: false });
  }
  const canvas = document.getElementById('map-canvas');
  const scale = document.getElementById('map-scale');
  if (!canvas || !scale || canvas.dataset.wired) return;
  canvas.dataset.wired = '1';
  const world = scale.firstElementChild;
  if (!S.mapScale) {
    // Start by fitting the map in the window (never larger than 1:1).
    const fit = Math.min(canvas.clientWidth / world.offsetWidth, canvas.clientHeight / world.offsetHeight);
    S.mapScale = Math.max(0.8, Math.min(1, fit));
    S.mapBase = S.mapScale;
  }
  const s = S.mapScale;
  scale.style.width = `${world.offsetWidth * s}px`;
  scale.style.height = `${world.offsetHeight * s}px`;
  world.style.transform = `scale(${s})`;
  canvas.addEventListener('wheel', (e) => {
    if (!e.ctrlKey && !e.metaKey) return; // plain wheel scrolls; Ctrl+wheel and pinch zoom
    e.preventDefault();
    zoomGesture(canvas, scale, world, e);
  }, { passive: false });
  canvas.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.target.closest('button, .map-card, .holder-card, .exp-card, .lane-head')) return;
    PAN.drag = { canvas, x: e.clientX, y: e.clientY, l: canvas.scrollLeft, t: canvas.scrollTop, moved: false };
    canvas.classList.add('panning');
    S.interacting = true;
  });
  canvas.addEventListener('dblclick', (e) => {
    const card = e.target.closest('[data-act="map-select"][data-id]');
    if (card) openBucket(card.dataset.id, 'overview');
  });
}

// Panning: one set of window listeners for the life of the app, and at most
// one scroll update per frame.
const PAN = { drag: null, nx: 0, ny: 0, frame: 0 };
window.addEventListener('mousemove', (e) => {
  const d = PAN.drag;
  if (!d) return;
  if (Math.abs(e.clientX - d.x) + Math.abs(e.clientY - d.y) > 3) d.moved = true;
  PAN.nx = d.l - (e.clientX - d.x); PAN.ny = d.t - (e.clientY - d.y);
  if (!PAN.frame) {
    PAN.frame = requestAnimationFrame(() => {
      PAN.frame = 0;
      if (PAN.drag) { PAN.drag.canvas.scrollLeft = PAN.nx; PAN.drag.canvas.scrollTop = PAN.ny; }
    });
  }
});
window.addEventListener('mouseup', () => {
  const d = PAN.drag;
  if (!d) return;
  if (d.moved) d.canvas.addEventListener('click', (ev) => ev.stopPropagation(), { capture: true, once: true });
  d.canvas.classList.remove('panning');
  PAN.drag = null; S.interacting = false;
});

// Zooming: while the wheel turns, only a transform changes (no layout, no
// scroll writes), once per frame. When it stops, the size and scroll position
// are settled in one go, and the level steps if the zoom went far enough.
const ZOOM = { active: false, frame: 0, timer: 0 };
function zoomGesture(canvas, wrap, world, e) {
  const r = canvas.getBoundingClientRect();
  if (!ZOOM.active) {
    ZOOM.active = true; S.interacting = true;
    ZOOM.s0 = S.mapScale || 1; ZOOM.s = ZOOM.s0;
    ZOOM.canvas = canvas; ZOOM.wrap = wrap; ZOOM.world = world;

    canvas.classList.add('zooming');
  }
  // The point under the pointer, in drawing coordinates, stays put.
  ZOOM.cx = e.clientX - r.left; ZOOM.cy = e.clientY - r.top;
  if (ZOOM.px === undefined || !ZOOM.anchored) {
    ZOOM.px = (ZOOM.cx + canvas.scrollLeft) / ZOOM.s0; ZOOM.py = (ZOOM.cy + canvas.scrollTop) / ZOOM.s0;
    ZOOM.anchored = true;
  }
  ZOOM.s = Math.max(0.55, Math.min(1.6, ZOOM.s * Math.exp(-e.deltaY * 0.0022)));
  ZOOM.ex = e.clientX; ZOOM.ey = e.clientY;
  if (!ZOOM.frame) {
    ZOOM.frame = requestAnimationFrame(() => {
      ZOOM.frame = 0;
      // Translate so the anchor lands under the pointer, relative to the
      // current (unchanged) scroll position.
      const tx = ZOOM.cx + ZOOM.canvas.scrollLeft - ZOOM.px * ZOOM.s;
      const ty = ZOOM.cy + ZOOM.canvas.scrollTop - ZOOM.py * ZOOM.s;
      ZOOM.world.style.transform = `translate(${tx}px, ${ty}px) scale(${ZOOM.s})`;
    });
  }
  clearTimeout(ZOOM.timer);
  ZOOM.timer = setTimeout(settleZoom, 140);
}

function settleZoom() {
  cancelAnimationFrame(ZOOM.frame); ZOOM.frame = 0;
  const { canvas, wrap, world, s, px, py, cx, cy } = ZOOM;
  ZOOM.active = false; ZOOM.anchored = false; ZOOM.px = undefined;
  S.mapScale = s;
  wrap.style.width = `${world.offsetWidth * s}px`;
  wrap.style.height = `${world.offsetHeight * s}px`;
  world.style.transform = `scale(${s})`;
  world.style.willChange = '';
  canvas.scrollLeft = px * s - cx;
  canvas.scrollTop = py * s - cy;
  canvas.classList.remove('zooming');
  S.interacting = false;
  const i = LEVELS.indexOf(repoPrefs().level);
  const rel = s / (S.mapBase || 1);
  if (rel > 1.3 && i < LEVELS.length - 1) stepLevel(1, { x: ZOOM.ex, y: ZOOM.ey });
  else if (rel < 0.75 && i > 0) stepLevel(-1, { x: ZOOM.ex, y: ZOOM.ey });
}

function expectationMenu(ids, x, y) {
  const list = ids.map((id) => S.board.expectations.find((e) => e.id === id)).filter(Boolean);
  if (list.length > 1) {
    menu(x, y, [{ label: `${list.length} expectations` }, ...list.map((e) => ({
      icon: STATE[stateOf(e)].icon, text: e.description, hint: STATE[stateOf(e)].label,
      run: () => setTimeout(() => expectationMenu([e.id], x, y), 0),
    }))]);
    return;
  }
  const e = list[0];
  if (!e) return;
  const st = stateOf(e);
  const from = e.fromBucketId || e.bucketId;
  const items = [{ label: `${e.description}` }];
  if (st === 'pending' || st === 'blocked') items.push({ icon: 'refresh', text: st === 'blocked' ? 'Unblock: back to in progress' : 'Start working on it', run: () => stepExpectation(e.id, 'start') });
  if (['pending', 'working', 'blocked'].includes(st)) items.push({ icon: 'flag', text: 'Deliver…', hint: nameOf(from), run: () => stepExpectation(e.id, 'deliver') });
  if (st === 'delivered') {
    items.push({ icon: 'check', text: 'Accept: it is met', hint: nameOf(e.bucketId), run: () => stepExpectation(e.id, 'accept') });
    items.push({ icon: 'undo', text: 'Send back…', run: () => stepExpectation(e.id, 'reopen') });
  }
  if ((st === 'delivered' || st === 'met') && e.deliveredFiles?.length) items.push({ icon: 'sidebyside', text: 'Compare with last delivery', run: () => compareDelivery(e.id) });
  if (st !== 'met' && st !== 'blocked') items.push({ icon: 'alert', text: 'Mark as blocked…', run: () => stepExpectation(e.id, 'block') });
  items.push('-');
  items.push({ icon: 'external', text: `Open ${nameOf(from)}`, run: () => openBucket(from, 'overview') });
  if (from !== e.bucketId) items.push({ icon: 'external', text: `Open ${nameOf(e.bucketId)}`, run: () => openBucket(e.bucketId, 'overview') });
  menu(x, y, items);
}

async function stepExpectation(id, step) {
  const e = S.board.expectations.find((x) => x.id === id);
  if (!e) return;
  const words = { start: 'is in progress', accept: 'is met', reopen: 'is back in progress', block: 'is blocked' };
  if (step === 'deliver') { deliverDialog(e); return; }
  let note = null;
  if (step === 'block' || step === 'reopen') {
    const r = await modal({
      title: step === 'block' ? 'What is in the way?' : 'Send the delivery back?',
      subtitle: esc(e.description),
      body: `<div class="field"><label>${step === 'block' ? 'Reason' : 'What still needs doing (optional)'}</label><textarea class="input" name="n" rows="2" autofocus placeholder="${step === 'block' ? 'e.g. Waiting on the paddle rig from animation' : 'e.g. The dark variant is too saturated'}"></textarea></div>`,
      actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, {
        label: step === 'block' ? 'Mark blocked' : 'Send back', kind: 'primary',
        value: (mm) => { const v = mm.querySelector('[name=n]').value.trim(); if (step === 'block' && !v) return false; return { v }; },
      }],
    });
    if (!r || r === 'cancel') return;
    note = r.v || null;
  }
  await act({ type: 'step', expectationId: id, step, files: [], note }, `“${e.description}” ${words[step]}`);
}

async function deliverDialog(e) {
  const worker = e.fromBucketId || e.bucketId;
  let files;
  try { files = (await api.files(worker)).files; } catch (err) { toast(String(err), 'err'); return; }
  const committed = files.filter((f) => f.committedHash);
  const dirty = files.filter((f) => f.status !== 'committed');
  const pre = new Set(e.deliveredFiles || []);
  const bk = bucketById(worker);
  const r = await modal({
    title: `Deliver “${e.description}”`,
    subtitle: `${e.fromBucketId && e.fromBucketId !== e.bucketId ? `${esc(nameOf(e.bucketId))} is told and accepts it to make it met.` : 'An own goal is met when you deliver it.'} The delivery is pinned to ${esc(bk.name)}'s latest commit${bk.lastCommit ? ` <span class="mono">${bk.lastCommit.id.slice(0, 7)}</span>` : ''}.`,
    wide: true,
    body: `${dirty.length ? `<div class="alert info">${icon('info')}<div>${dirty.length} file${dirty.length === 1 ? ' has' : 's have'} uncommitted changes. Commit first if they are part of this delivery; the delivery uses what is committed.</div></div>` : ''}
      <div class="field"><label>Files that satisfy it <span class="faint">(optional)</span></label>
      <div class="pick-list">${committed.map((f) => `<label class="pick"><input type="checkbox" name="f" value="${esc(f.path)}" ${pre.has(f.path) ? 'checked' : ''}><span style="color:${kindColor(f.path)}">${icon(kindIcon(f.path), 'sm')}</span><span class="grow ellipsis">${esc(f.path)}</span>${f.status === 'modified' ? '<span class="pill modified">changed since</span>' : ''}</label>`).join('') || '<div class="faint pad">Nothing committed in this bucket yet.</div>'}</div></div>`,
    actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, {
      label: 'Deliver', kind: 'primary', value: (mm) => ({ files: [...mm.querySelectorAll('[name=f]:checked')].map((x) => x.value) }),
    }],
  });
  if (!r || r === 'cancel') return;
  await act({ type: 'step', expectationId: e.id, step: 'deliver', files: r.files, note: null },
    (res) => (res?.status === 'met' ? `“${e.description}” is met` : `Delivered to ${nameOf(e.bucketId)}. It is met once they accept it.`));
}

async function manifestOf(bucketId, commitId) {
  const key = `${bucketId}|${commitId || ''}`;
  if (!S.manifests.has(key)) S.manifests.set(key, await api.manifest(bucketId, commitId || null));
  return S.manifests.get(key);
}

/** Compare what was delivered with the working copy now, file by file. */
async function compareDelivery(id) {
  const e = S.board.expectations.find((x) => x.id === id);
  if (!e?.deliveredFiles?.length) return;
  const worker = e.fromBucketId || e.bucketId;
  let manifest;
  try { manifest = await manifestOf(worker, e.deliveredCommitId); } catch (err) { toast(String(err), 'err'); return; }
  let current = 0;
  const host = document.getElementById('overlay');
  const scrim = document.createElement('div');
  scrim.className = 'scrim';
  scrim.innerHTML = `<div class="modal compare"><header class="row"><div class="grow"><h2>${esc(e.description)}</h2><p>Delivered at commit <span class="mono">${(e.deliveredCommitId || '').slice(0, 7)}</span> compared with ${esc(nameOf(worker))}'s working copy now.</p></div>
    <div class="seg">${e.deliveredFiles.map((f, i) => `<button data-i="${i}" class="${i === 0 ? 'on' : ''}">${esc(f.split('/').pop())}</button>`).join('')}</div>
    <button class="btn icon ghost" data-close>${icon('x')}</button></header><div class="compare-body" id="compare-host"></div></div>`;
  host.appendChild(scrim);
  const close = () => { disposeViewer(); scrim.remove(); document.removeEventListener('keydown', onKey, true); render({ keepViewer: false }); };
  const onKey = (ev) => { if (ev.key === 'Escape') { ev.stopPropagation(); close(); } };
  document.addEventListener('keydown', onKey, true);
  scrim.querySelector('[data-close]').addEventListener('click', close);
  scrim.addEventListener('mousedown', (ev) => { if (ev.target === scrim) close(); });
  const show = () => {
    const path = e.deliveredFiles[current];
    const entry = manifest.find((x) => x.path === path);
    showFile(scrim.querySelector('#compare-host'), {
      bucketId: worker, path, status: null,
      left: entry ? { source: object(entry.hash), label: 'Delivered', sub: (e.deliveredCommitId || '').slice(0, 7) } : null,
      right: { source: working, label: 'Working copy now' },
    });
  };
  scrim.querySelectorAll('.seg [data-i]').forEach((b) => b.addEventListener('click', () => {
    current = +b.dataset.i;
    scrim.querySelectorAll('.seg [data-i]').forEach((x) => x.classList.toggle('on', x === b));
    show();
  }));
  show();
}

/** Thumbnails of delivered files, read at the commit they were pinned to. */
async function hydrateThumbs() {
  const tiles = [...document.querySelectorAll('[data-thumb]')].filter((t) => !t.querySelector('img'));
  for (const tile of tiles) {
    const key = tile.dataset.thumb;
    if (S.thumbs.has(key) || S.thumbLoading?.has(key)) continue;
    const [bucketId, path, commitId] = key.split('|');
    if (fileKind(path) !== 'image') continue;
    S.thumbLoading = S.thumbLoading || new Set(); S.thumbLoading.add(key);
    try {
      const m = await manifestOf(bucketId, commitId || null);
      const entry = m.find((x) => x.path === path);
      const p = await api.preview(bucketId, path, entry ? object(entry.hash) : working);
      if (p.dataUrl) {
        S.thumbs.set(key, p.dataUrl);
        document.querySelectorAll(`[data-thumb="${CSS.escape(key)}"]`).forEach((t) => { t.innerHTML = `<img src="${p.dataUrl}" alt="">`; });
      }
    } catch { /* keep the placeholder */ } finally { S.thumbLoading.delete(key); }
  }
}

async function joinHolder(bucketId) {
  const m = S.model;
  const blocked = new Set([bucketId, ...descendantsOf(bucketId), ...m.directHolders(bucketId)]);
  const options = S.order.filter((id) => !blocked.has(id));
  const r = await modal({
    title: `Put ${nameOf(bucketId)} in a bucket`,
    subtitle: 'A bucket can sit in several buckets at once, for example in a discipline and in a place. Folders on disk do not move.',
    body: `<div class="pick-list">${options.map((id) => `<label class="pick"><input type="checkbox" name="h" value="${id}"><span class="dot" style="--c:${S.colors[id]}"></span><span class="grow">${esc(nameOf(id))}</span>${bucketById(id).kind ? `<span class="faint">${esc(bucketById(id).kind)}</span>` : ''}</label>`).join('') || '<div class="faint pad">No other bucket can hold it.</div>'}</div>
      <button class="btn sm ghost" data-v="new">${icon('plus', 'sm')}New holding bucket…</button>`,
    onMount: (mm) => mm.querySelector('[data-v="new"]').addEventListener('click', () => { mm.querySelector('[data-i="0"]')?.click(); setTimeout(() => newBucket(true, [bucketId]), 0); }),
    actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, { label: 'Add', kind: 'primary', value: (mm) => [...mm.querySelectorAll('[name=h]:checked')].map((x) => x.value) }],
  });
  if (!Array.isArray(r) || !r.length) return;
  for (const h of r) {
    // eslint-disable-next-line no-await-in-loop
    await act({ type: 'hold', holderId: h, memberIds: [bucketId], remove: false }, `${nameOf(bucketId)} is now in ${nameOf(h)}`);
  }
}

function descendantsOf(id) {
  const out = new Set(); const stack = [...(S.model.members.get(id) || [])];
  while (stack.length) { const x = stack.pop(); if (!out.has(x)) { out.add(x); stack.push(...(S.model.members.get(x) || [])); } }
  return out;
}

async function leaveHolder(bucketId, holderId) {
  const ok = await confirmBox(`Take ${nameOf(bucketId)} out of ${nameOf(holderId)}?`, 'Only the grouping changes. Files, history and expectations stay as they are.', 'Take out');
  if (ok) act({ type: 'hold', holderId, memberIds: [bucketId], remove: true }, `${nameOf(bucketId)} is no longer in ${nameOf(holderId)}`);
}

async function newBucket(holder = false, members = []) {
  const kinds = [...new Set(['discipline', 'place', ...S.model.kinds])];
  const r = await modal({
    title: holder ? 'New holding bucket' : 'New bucket',
    subtitle: holder ? 'A bucket that holds other buckets, like a discipline (texturing) or a place (Island Market). Buckets can sit in several at once.' : 'A new folder in the repository with its own history.',
    wide: holder,
    body: `<div class="field"><label>Name</label><input class="input" name="n" autofocus placeholder="${holder ? 'e.g. Island Market' : 'e.g. foliage'}"></div>
      ${holder ? `<div class="field"><label>Kind</label><div class="seg" data-g="kind">${kinds.map((k, i) => `<button type="button" data-k="${esc(k)}" class="${i === 0 ? 'on' : ''}">${esc(k[0].toUpperCase() + k.slice(1))}</button>`).join('')}<button type="button" data-k="">None</button></div><div class="hint">Each kind becomes a Group by lens on the map.</div></div>
      <div class="field"><label>Holds</label><div class="pick-list">${S.order.map((id) => `<label class="pick"><input type="checkbox" name="m" value="${id}" ${members.includes(id) ? 'checked' : ''}><span class="dot" style="--c:${S.colors[id]}"></span><span class="grow">${esc(nameOf(id))}</span></label>`).join('')}</div></div>`
        : `<div class="field"><label>Put it in <span class="faint">(optional)</span></label><div class="pick-list">${S.model.holders.map((id) => `<label class="pick"><input type="checkbox" name="h" value="${id}"><span class="sq" style="--c:${S.colors[id]}"></span><span class="grow">${esc(nameOf(id))}</span></label>`).join('') || '<div class="faint pad">No holding buckets yet.</div>'}</div></div>`}`,
    onMount: (mm) => mm.querySelectorAll('[data-g="kind"] button').forEach((b) => b.addEventListener('click', () => mm.querySelectorAll('[data-g="kind"] button').forEach((x) => x.classList.toggle('on', x === b)))),
    actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, {
      label: 'Create', kind: 'primary',
      value: (mm) => {
        const n = mm.querySelector('[name=n]').value.trim();
        if (!n) { mm.querySelector('[name=n]').focus(); return false; }
        return { n, kind: mm.querySelector('[data-g="kind"] .on')?.dataset.k || null, members: [...mm.querySelectorAll('[name=m]:checked')].map((x) => x.value), holders: [...mm.querySelectorAll('[name=h]:checked')].map((x) => x.value) };
      },
    }],
  });
  if (!r || r === 'cancel') return;
  const made = await act({ type: 'create', name: r.n, holderIds: r.holders, kind: r.kind }, `Created ${r.n}`);
  if (!made) return;
  const id = S.board.buckets.find((b) => b.name === r.n)?.id;
  if (id && r.members.length) await act({ type: 'hold', holderId: id, memberIds: r.members, remove: false }, `${r.n} holds ${r.members.length} bucket${r.members.length === 1 ? '' : 's'}`);
}

async function chooseMyBuckets() {
  const mine = myBuckets();
  const r = await modal({
    title: 'Buckets you work in',
    subtitle: 'Waiting on me lists deliveries to these buckets and requests they have to deliver. Picking a holding bucket includes everything in it. Kept on this computer.',
    body: `<div class="pick-list">${S.order.map((id) => `<label class="pick"><input type="checkbox" name="b" value="${id}" ${mine.has(id) ? 'checked' : ''}><span class="${S.model.isHolder(id) ? 'sq' : 'dot'}" style="--c:${S.colors[id]}"></span><span class="grow">${esc(nameOf(id))}</span>${S.model.isHolder(id) ? `<span class="faint">holds ${S.model.members.get(id).size}</span>` : ''}</label>`).join('')}</div>`,
    actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, { label: 'Save', kind: 'primary', value: (mm) => [...mm.querySelectorAll('[name=b]:checked')].map((x) => x.value) }],
  });
  if (!Array.isArray(r)) return;
  repoPrefs().mine = r; savePrefs(); render();
}

/** Ctrl+K: jump to a bucket, a file or an expectation. */
async function palette() {
  if (document.querySelector('.scrim')) return;
  const items = [
    ...S.board.buckets.map((b) => ({ kind: 'bucket', text: b.name, hint: S.model.isHolder(b.id) ? 'holds buckets' : b.path, run: () => openBucket(b.id, 'overview'), c: S.colors[b.id] })),
    ...S.board.expectations.map((e) => ({ kind: 'expectation', text: e.description, hint: `${e.fromBucketId ? nameOf(e.fromBucketId) : 'own goal'} → ${nameOf(e.bucketId)} · ${STATE[stateOf(e)].label}`, run: () => openBucket(e.fromBucketId || e.bucketId, 'overview'), c: STATE[stateOf(e)].color })),
    ...Object.entries(S.mapFiles).flatMap(([bid, list]) => list.map((f) => ({ kind: 'file', text: f.path.split('/').pop(), hint: `${nameOf(bid)}/${f.path}`, run: async () => { await openBucket(bid, 'files'); S.selected = f.path; render(); }, c: kindColor(f.path) }))),
  ];
  if (!Object.keys(S.mapFiles).length) loadMapFiles().catch(() => {});
  const host = document.getElementById('overlay');
  const scrim = document.createElement('div');
  scrim.className = 'scrim top';
  scrim.innerHTML = `<div class="palette"><div class="search">${icon('search', 'sm')}<input class="input" placeholder="Jump to a bucket, file or expectation" autofocus></div><div class="results"></div></div>`;
  host.appendChild(scrim);
  const input = scrim.querySelector('input'); const res = scrim.querySelector('.results');
  let shown = []; let at = 0;
  const close = () => { scrim.remove(); };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    shown = items.filter((it) => !q || `${it.text} ${it.hint}`.toLowerCase().includes(q)).slice(0, 40);
    at = Math.min(at, Math.max(0, shown.length - 1));
    res.innerHTML = shown.map((it, i) => `<button class="${i === at ? 'on' : ''}" data-i="${i}"><span class="dot" style="--c:${it.c}"></span><span class="ellipsis grow">${esc(it.text)}</span><span class="faint ellipsis" style="max-width:45%">${esc(it.hint)}</span><span class="kind">${it.kind}</span></button>`).join('') || '<div class="faint pad">Nothing matches.</div>';
  };
  draw();
  input.focus();
  input.addEventListener('input', () => { at = 0; draw(); });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') close();
    if (e.key === 'ArrowDown') { at = Math.min(shown.length - 1, at + 1); draw(); e.preventDefault(); }
    if (e.key === 'ArrowUp') { at = Math.max(0, at - 1); draw(); e.preventDefault(); }
    if (e.key === 'Enter' && shown[at]) { close(); shown[at].run(); }
  });
  res.addEventListener('click', (e) => { const b = e.target.closest('[data-i]'); if (b) { close(); shown[+b.dataset.i].run(); } });
  scrim.addEventListener('mousedown', (e) => { if (e.target === scrim) close(); });
}

// ---------------- activity ----------------

function activityView() {
  const items = S.activity;
  let body = `<div class="loading"><div class="spinner"></div></div>`;
  if (items) {
    let last = ''; body = '';
    for (const it of items) {
      const day = dayLabel(it.commit.createdAt);
      if (day !== last) { body += `<div class="day">${esc(day)}</div>`; last = day; }
      body += `<div class="timeline-item" data-act="goto-commit" data-bucket="${it.commit.bucketId}" data-id="${it.commit.id}">
        <span class="time">${clock(it.commit.createdAt)}</span>
        <span class="chip"><span class="dot" style="--c:${S.colors[it.commit.bucketId]}"></span>${esc(it.bucketName)}</span>
        <span class="msg grow ellipsis">${esc(it.commit.message)}</span>
        <span class="muted">${it.commit.files} files</span><span class="mono faint">${it.commit.id.slice(0, 8)}</span>
      </div>`;
    }
    if (!items.length) body = `<div class="empty">${icon('activity')}<div class="big">No commits yet</div></div>`;
  }
  return `<div class="page-head"><div class="grow"><h1>Activity</h1><div class="sub">Every commit across the pipeline, newest first.</div></div></div>
    <div class="page-body" data-scroll="activity" style="max-width:1000px">${body}</div>`;
}

// ---------------- locks ----------------

function locksView() {
  const all = S.board.locks;
  const list = all.filter((l) => S.lockFilter === 'all' || (S.lockFilter === 'mine' ? l.mine : !l.mine));
  const rows = list.map((l) => {
    const [dir, name] = splitPath(l.path);
    return `<tr>
      <td><div class="row"><span style="color:${kindColor(l.path)}">${icon(kindIcon(l.path), 'sm')}</span><div><div style="font-weight:500">${esc(name)}</div><div class="faint" style="font-size:11px">${esc(dir)}</div></div></div></td>
      <td><span class="chip"><span class="dot" style="--c:${S.colors[l.bucketId]}"></span>${esc(nameOf(l.bucketId))}</span></td>
      <td><div class="row">${avatar(l.owner)}<span>${l.mine ? '<b>You</b>' : esc(l.owner)}</span></div></td>
      <td class="muted" title="${new Date(l.createdAt).toLocaleString()}">${ago(l.createdAt)}</td>
      <td class="actions">
        <button class="btn sm ghost" data-act="goto-file" data-bucket="${l.bucketId}" data-path="${esc(l.path)}">${icon('eye', 'sm')}View</button>
        <button class="btn sm ${l.mine ? '' : 'danger'}" data-act="unlock-row" data-bucket="${l.bucketId}" data-path="${esc(l.path)}" data-owner="${esc(l.owner)}" data-mine="${l.mine}">${icon('unlock', 'sm')}${l.mine ? 'Unlock' : 'Break lock'}</button>
      </td></tr>`;
  }).join('');
  return `<div class="page-head"><div class="grow"><h1>Locks</h1><div class="sub">Locked files can only be committed by the person holding the lock. Lock scenes and maps before you open them.</div></div>
      <div class="seg">${[['all', `All ${all.length}`], ['mine', `Mine ${all.filter((l) => l.mine).length}`], ['others', 'Others']].map(([k, t]) => `<button class="${S.lockFilter === k ? 'on' : ''}" data-act="lock-filter" data-f="${k}">${t}</button>`).join('')}</div></div>
    <div class="page-body" data-scroll="locks">${list.length ? `<table class="table"><thead><tr><th>File</th><th>Bucket</th><th>Held by</th><th>Since</th><th></th></tr></thead><tbody>${rows}</tbody></table>`
      : `<div class="empty">${icon('unlock')}<div class="big">No locks</div><div>Lock a file from a bucket's Files tab.</div></div>`}</div>`;
}

// ---------------- welcome & settings ----------------

function renderWelcome() {
  const st = S.status;
  root.innerHTML = `<div class="welcome"><div class="welcome-card">
    <div class="logo"><img src="assets/logo.png" alt=""><div><h1>Buckets</h1><p>Pipeline board, visual diffs and file locks for your game assets.</p></div></div>
    ${st?.error ? `<div class="alert">${icon('alert')}<div>${esc(st.error)}</div></div>` : ''}
    ${st && !st.cli.path ? `<div class="alert info">${icon('info')}<div>The <span class="mono">buckets</span> CLI was not found. Browsing works without it, but committing, locking and finalizing need it. Set its path in Settings.</div></div>` : ''}
    <div class="row"><button class="btn primary" data-act="choose-repo">${icon('folder', 'sm')}Open repository…</button>
      <button class="btn ghost" data-act="settings">${icon('settings', 'sm')}Settings</button></div>
    ${st?.recent?.length ? `<div><div class="nav-label" style="padding-left:2px">Recent</div><div class="recent">${st.recent.map((p) => `<button data-act="open-recent" data-path="${esc(p)}">${icon('folder')}<div class="grow"><div style="font-weight:600">${esc(p.split(/[\\/]/).pop())}</div><div class="muted mono ellipsis">${esc(p)}</div></div>${icon('chevronRight', 'sm')}</button>`).join('')}</div></div>` : ''}
    <p class="faint" style="font-size:12px">Pick the folder that holds <span class="mono">.buckets</span>, or any folder inside it. New repositories are made with <span class="mono">buckets init</span>.</p>
  </div></div>`;
}

async function settingsDialog() {
  const st = S.status;
  const s = st.settings;
  const result = await modal({
    title: 'Settings',
    wide: true,
    body: `<div class="field"><label>buckets CLI</label>
        <input class="input mono" name="cli" placeholder="${esc(st.cli.path || 'Found automatically on PATH')}" value="${esc(s.cliPath || '')}">
        <div class="hint">${st.cli.path ? `Using ${esc(st.cli.path)}${st.cli.version ? ` · ${esc(st.cli.version)}` : ''}` : 'Not found. Install buckets or enter the full path.'}</div></div>
      <div class="field"><label>Appearance</label>
        <div class="seg" data-g="theme">${[['system', 'System'], ['dark', 'Dark'], ['light', 'Light']].map(([k, t]) => `<button type="button" class="${s.theme === k ? 'on' : ''}" data-theme="${k}">${t}</button>`).join('')}</div></div>
      <div class="field"><div class="row"><button type="button" class="switch ${s.similarityCheck ? 'on' : ''}" data-v="sim"></button><label style="margin:0">Warn about duplicate expectations</label></div>
        <div class="hint">Uses semantic search on the server. The first use downloads a 90 MB model, so adding an expectation can take a while.</div></div>
      ${st.repo ? `<div class="field"><label>Remote store for ${esc(st.repo.name)}</label>
        <input class="input mono" name="remote" placeholder="/mnt/nas/buckets-store" value="${esc(st.repo.remote || '')}">
        <div class="hint">A shared folder (e.g. a NAS mount) where Push copies committed objects and Pull fetches them.</div></div>` : ''}
      <div class="field"><label>Identity</label><div class="row">${avatar(st.me)}<span class="mono">${esc(st.me)}</span></div>
        <div class="hint">Locks are held under this name. Set <span class="mono">BUCKETS_USER</span> before starting the app to change it.</div></div>`,
    onMount: (m) => {
      m.querySelectorAll('[data-theme]').forEach((b) => b.addEventListener('click', () => {
        m.querySelectorAll('[data-theme]').forEach((x) => x.classList.toggle('on', x === b));
        S.status.settings.theme = b.dataset.theme; applyTheme();
      }));
      m.querySelector('[data-v="sim"]').addEventListener('click', (e) => e.currentTarget.classList.toggle('on'));
    },
    actions: [
      { label: 'Cancel', kind: 'ghost', value: 'cancel' },
      {
        label: 'Save', kind: 'primary',
        value: (m) => ({
          cliPath: m.querySelector('[name=cli]').value,
          theme: m.querySelector('[data-theme].on')?.dataset.theme || 'system',
          similarityCheck: m.querySelector('[data-v="sim"]').classList.contains('on'),
          remote: m.querySelector('[name=remote]')?.value.trim(),
        }),
      },
    ],
  });
  if (!result || result === 'cancel') { S.status.settings.theme = s.theme; applyTheme(); return; }
  try {
    const { remote, ...patch } = result;
    await api.settings(patch);
    if (st.repo && remote && remote !== (st.repo.remote || '')) await api.action({ type: 'remoteSet', path: remote });
    S.status = await api.status();
    applyTheme();
    toast('Settings saved');
    render({ keepViewer: true });
  } catch (e) { toast(String(e), 'err'); }
}

// ---------------- events ----------------

async function openBucket(id, tab, commitId = null) {
  const switching = S.bucketId !== id;
  S.view = 'bucket'; S.bucketId = id;
  if (tab) S.tab = tab; else if (switching) S.tab = 'overview';
  if (switching) { S.files = null; S.history = null; S.selected = null; S.filter = ''; S.checked.clear(); S.commitId = null; S.commitChanges = null; }
  if (commitId) { S.commitId = commitId; S.commitChanges = null; S.selected = null; }
  render();
  try {
    await loadBucket(!switching || !!commitId);
    if (S.tab === 'history') await loadCommit();
    render();
  } catch (e) { toast(String(e), 'err'); }
}

async function loadCommit() {
  if (!S.history?.length) return;
  if (!S.commitId) S.commitId = S.history[0].id;
  const id = S.commitId;
  S.commitChanges = null;
  const changes = await api.commitChanges(S.bucketId, id);
  if (S.commitId === id) S.commitChanges = changes;
}

root.addEventListener('click', async (e) => {
  const el = e.target.closest('[data-act]');
  if (!el) return;
  const a = el.dataset.act;
  const id = el.dataset.id;
  switch (a) {
    case 'nav':
      S.view = el.dataset.view; S.filter = '';
      if (S.view === 'activity') { render(); S.activity = await api.activity().catch((err) => { toast(String(err), 'err'); return []; }); }
      render(); break;
    case 'open-bucket': e.stopPropagation(); await openBucket(id, el.dataset.tab); break;
    case 'open-folder': e.stopPropagation(); api.open(id).catch((err) => toast(String(err), 'err')); break;
    case 'tab':
      S.tab = el.dataset.tab; S.selected = null; S.filter = '';
      render();
      if (S.tab === 'history') { await loadCommit().catch((err) => toast(String(err), 'err')); render(); }
      break;
    case 'select-file':
      if (e.target.closest('.actions, .check')) return;
      S.selected = el.dataset.path; render({ keepViewer: true }); break;
    case 'check-file': {
      const p = el.dataset.path;
      if (S.checked.has(p)) S.checked.delete(p); else S.checked.add(p);
      render({ keepViewer: true }); break;
    }
    case 'clear-checked': S.checked.clear(); render({ keepViewer: true }); break;
    case 'lock-checked': lockFiles([...S.checked].filter((p) => !S.files.files.find((f) => f.path === p)?.lock)); break;
    case 'unlock-checked': unlockFiles([...S.checked]); break;
    case 'lock': lockFiles([el.dataset.path]); break;
    case 'unlock': unlockFiles([el.dataset.path]); break;
    case 'file-filter': S.fileFilter = el.dataset.f; render({ keepViewer: true }); break;
    case 'lock-filter': S.lockFilter = el.dataset.f; render(); break;
    case 'select-commit':
      S.commitId = id; S.selected = null; S.commitChanges = null; render();
      await loadCommit().catch((err) => toast(String(err), 'err')); render(); break;
    case 'goto-commit':
      await openBucket(el.dataset.bucket, 'history', id); break;
    case 'goto-file':
      await openBucket(el.dataset.bucket, 'files'); S.selected = el.dataset.path; render(); break;
    case 'unlock-row': {
      const mine = el.dataset.mine === 'true';
      if (!mine) {
        const ok = await confirmBox(`Break ${el.dataset.owner}'s lock?`, `<span class="mono">${esc(el.dataset.path)}</span><div style="margin-top:8px">They may be in the middle of editing this file.</div>`, 'Break lock', true);
        if (!ok) return;
      }
      act({ type: 'unlock', bucketId: el.dataset.bucket, paths: [el.dataset.path], force: !mine }, 'Lock released'); break;
    }
    case 'pick-pebble':
      if (S.pebbles.has(id)) S.pebbles.delete(id); else S.pebbles.add(id);
      render(); break;
    case 'toggle-done':
      if (S.showDone.has(id)) S.showDone.delete(id); else S.showDone.add(id);
      render(); break;
    case 'finalize': finalize(id); break;
    case 'new-expectation': e.stopPropagation(); newExpectation(id, el.dataset.from || null); break;
    case 'map-select':
      if (e.target.closest('[data-act="map-file"]')) return;
      if (S.view === 'map' && ['connections', 'files'].includes(repoPrefs().level)) { S.mapSel = id; render(); break; }
      S.mapSel = S.mapSel === id ? null : id; render(); break;
    case 'map-exp': e.stopPropagation(); expectationMenu(el.dataset.ids.split(','), e.clientX, e.clientY); break;
    case 'map-file': e.stopPropagation(); await openBucket(id, 'files'); S.selected = el.dataset.path; render(); break;
    case 'map-level': setLevel(el.dataset.level); break;
    case 'map-zoom': stepLevel(+el.dataset.d); break;
    case 'map-filter': repoPrefs().filter = el.dataset.f; savePrefs(); render(); break;
    case 'map-lens': repoPrefs().lens = el.dataset.lens || null; savePrefs(); S.mapScale = null; render(); break;
    case 'map-show': { const sh = repoPrefs().show; sh[el.dataset.k] = !sh[el.dataset.k]; savePrefs(); render(); break; }
    case 'holder-eye': {
      e.stopPropagation();
      const p = repoPrefs(); const h = new Set(p.hidden || []);
      if (h.has(id)) h.delete(id); else h.add(id);
      p.hidden = [...h]; savePrefs(); render(); break;
    }
    case 'exp-step': e.stopPropagation(); stepExpectation(id, el.dataset.step); break;
    case 'exp-more': {
      e.stopPropagation();
      const r = el.getBoundingClientRect();
      expectationMenu([id], r.left, r.bottom + 4); break;
    }
    case 'compare-delivery': e.stopPropagation(); compareDelivery(id); break;
    case 'join-holder': joinHolder(S.bucketId); break;
    case 'leave-holder': e.stopPropagation(); leaveHolder(S.bucketId, el.dataset.holder); break;
    case 'new-bucket': e.stopPropagation(); newBucket(!!el.dataset.holder); break;
    case 'my-buckets': chooseMyBuckets(); break;
    case 'palette': palette(); break;
    case 'unlock-mine': {
      const mine = S.board.locks.filter((l) => l.bucketId === S.bucketId && l.mine).map((l) => l.path);
      if (mine.length) act({ type: 'unlock', bucketId: S.bucketId, paths: mine, force: false }, `Unlocked ${mine.length} file${mine.length === 1 ? '' : 's'}`);
      break;
    }
    case 'commit': commit(); break;
    case 'push': act({ type: 'push' }, (r) => (r?.objects_copied != null ? `Pushed ${r.objects_copied} object(s), ${r.objects_already_there} already there` : 'Pushed')); break;
    case 'pull': pull(false); break;
    case 'refresh': refresh(); break;
    case 'settings': settingsDialog(); break;
    case 'choose-repo': api.chooseRepo().catch((err) => toast(String(err), 'err')); break;
    case 'open-recent': api.openRepo(el.dataset.path).catch((err) => toast(String(err), 'err')); break;
    case 'repo-menu': {
      const r = el.getBoundingClientRect();
      const recent = (S.status.recent || []).filter((p) => p !== S.status.repo.root);
      menu(r.left, r.bottom + 6, [
        ...(recent.length ? [{ label: 'Recent' }, ...recent.map((p) => ({ icon: 'folder', text: p.split(/[\\/]/).pop(), hint: shortPath(p), run: () => api.openRepo(p).catch((err) => toast(String(err), 'err')) })), '-'] : []),
        { icon: 'folder', text: 'Open repository…', run: () => api.chooseRepo().catch((err) => toast(String(err), 'err')) },
        { icon: 'external', text: 'Show repository folder', run: () => bucketsRootOpen() },
      ]);
      break;
    }
    case 'bucket-menu': {
      const r = el.getBoundingClientRect();
      menu(r.right - 240, r.bottom + 6, [
        { icon: 'stash', text: 'Stash changes', run: () => stash(false) },
        { icon: 'undo', text: 'Restore last stash', run: () => stash(true) },
        '-',
        { icon: 'download', text: 'Pull, overwriting local edits', run: () => pull(true) },
        { icon: 'plus', text: 'New expectation here', run: () => newExpectation(S.bucketId) },
      ]);
      break;
    }
    default: break;
  }
});

function bucketsRootOpen() {
  const first = S.board?.buckets[0];
  if (first) api.open(first.id, null, false).catch((err) => toast(String(err), 'err'));
}

async function pull(force) {
  if (force) {
    const ok = await confirmBox('Pull and overwrite local edits?', 'Files you changed but did not commit are replaced by the latest committed versions.', 'Pull and overwrite', true);
    if (!ok) return;
  }
  act({ type: 'pull', bucketId: S.bucketId, force }, (r) => {
    if (!r || typeof r !== 'object') return 'Pulled';
    const parts = [`${r.updated?.length ?? 0} updated`, `${r.removed?.length ?? 0} removed`];
    if (r.conflicts?.length) parts.push(`${r.conflicts.length} skipped because of local edits`);
    return `Pulled ${nameOf(S.bucketId)}: ${parts.join(', ')}`;
  });
}

async function stash(pop) {
  if (!pop) {
    const msg = await modal({
      title: 'Stash changes', subtitle: 'Set your uncommitted changes aside and go back to the last commit. Restore them later from the same menu.',
      body: '<div class="field"><label>Note (optional)</label><input class="input" name="m" placeholder="e.g. trying a darker mortar" autofocus></div>',
      actions: [{ label: 'Cancel', kind: 'ghost', value: 'cancel' }, { label: 'Stash', kind: 'primary', value: (m) => ({ m: m.querySelector('[name=m]').value }) }],
    });
    if (!msg || msg === 'cancel') return;
    act({ type: 'stash', bucketId: S.bucketId, pop: false, message: msg.m || null }, 'Changes stashed');
  } else {
    act({ type: 'stash', bucketId: S.bucketId, pop: true, message: null }, 'Stash restored');
  }
}

root.addEventListener('change', async (e) => {
  if (e.target.dataset.act !== 'map-center') return;
  S.mapSel = e.target.value;
  if (repoPrefs().level === 'files') { render(); await loadFilesNeeds(); }
  render();
});

root.addEventListener('input', (e) => {
  const el = e.target;
  if (el.dataset.act === 'filter') {
    S.filter = el.value;
    const pos = el.selectionStart;
    render({ keepViewer: true });
    const again = root.querySelector('[data-act="filter"]');
    again?.focus(); again?.setSelectionRange(pos, pos);
  }
  if (el.dataset.act === 'draft') {
    S.draft[S.bucketId] = el.value;
    const btn = root.querySelector('[data-act="commit"]');
    if (btn) btn.disabled = !el.value.trim();
  }
});

document.addEventListener('keydown', (e) => {
  if (document.querySelector('.scrim')) return;
  const typing = e.target.closest?.('input, textarea, select');
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && e.target.id === 'commit-msg') { e.preventDefault(); commit(); return; }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'r') { e.preventDefault(); refresh(); return; }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); palette(); return; }
  if (S.view === 'map' && (e.ctrlKey || e.metaKey) && ['+', '=', '-', '_'].includes(e.key)) {
    e.preventDefault(); stepLevel(e.key === '+' || e.key === '=' ? 1 : -1); return;
  }
  if (S.view === 'map' && !typing && e.key === 'Escape' && S.mapSel) { S.mapSel = null; render(); return; }
  if (typing) { if (e.key === 'Escape') e.target.blur(); return; }
  if (e.key === '/' && root.querySelector('[data-act="filter"]')) { e.preventDefault(); root.querySelector('[data-act="filter"]').focus(); return; }
  if (S.view === 'bucket' && (e.key === 'ArrowDown' || e.key === 'ArrowUp' || e.key === 'j' || e.key === 'k')) {
    const items = [...root.querySelectorAll('[data-act="select-file"]')];
    if (!items.length) return;
    const i = items.findIndex((x) => x.dataset.path === S.selected);
    const n = Math.min(items.length - 1, Math.max(0, i + (e.key === 'ArrowDown' || e.key === 'j' ? 1 : -1)));
    S.selected = items[n].dataset.path; e.preventDefault();
    render({ keepViewer: true });
    root.querySelector('.list-item.on')?.scrollIntoView({ block: 'nearest' });
  }
});

// Refresh when the window comes back into focus (artists save from other apps),
// and every 20 s while visible.
window.addEventListener('focus', () => { if (S.status?.repo) refresh({ quiet: true }); });
setInterval(() => {
  if (document.visibilityState === 'visible' && S.status?.repo && !document.querySelector('.scrim') && !S.busy && !S.interacting) refresh({ quiet: true });
}, 20000);

// ---------------- start ----------------

(async function start() {
  // Ask for the status and the board at the same time, and draw once.
  const board = api.board().catch((e) => ({ error: e }));
  try {
    S.status = await api.status();
  } catch (e) {
    S.status = { repo: null, error: String(e), recent: [], cli: {}, settings: { theme: 'system' }, me: '' };
  }
  applyTheme();
  if (!S.status.repo) { renderWelcome(); return; }
  const b = await board;
  if (b?.error) toast(String(b.error), 'err'); else await loadBoard(b);
  if (prefs.view && prefs.view !== 'bucket') S.view = prefs.view;
  if (S.status.open) { await openFromHint(S.status.open); return; }
  if (S.view === 'map' && repoPrefs().level === 'files') await loadFilesNeeds().catch((e) => toast(String(e), 'err'));
  // The one draw. Without it the window stays on its background colour: the
  // quiet 20 s refresh skips drawing when the board has not changed.
  render();
})();

/** BUCKETS_OPEN="view=map,level=files,lens=discipline,select=brick" or
 *  "bucket=brick,tab=overview,compare=Brick set": start on a given view. */
async function openFromHint(hint) {
  const o = Object.fromEntries(hint.split(',').map((kv) => kv.split('=').map((x) => x.trim())));
  const byName = (n) => S.board.buckets.find((b) => b.name === n)?.id;
  const p = repoPrefs();
  if (o.level) p.level = LEVEL_ALIAS[o.level] || o.level;
  if ('lens' in o) p.lens = o.lens || null;
  if (o.filter) p.filter = o.filter;
  if (o.mine) p.mine = o.mine.split('+').map(byName).filter(Boolean);
  if (o.view) S.view = o.view;
  if (o.select) S.mapSel = byName(o.select) || null;
  S.mapScale = null;
  if (o.bucket && byName(o.bucket)) await openBucket(byName(o.bucket), o.tab || 'overview');
  else {
    if (p.level === 'files') await loadFilesNeeds();
    render();
    if (S.mapSel && p.level === 'groups') restoreInterest({ id: S.mapSel });
  }
  if (o.compare) {
    const e = S.board.expectations.find((x) => x.description.startsWith(o.compare));
    if (e) await compareDelivery(e.id);
  }
  if (o.palette) palette();
  if (o.bench) {
    const { runBench } = await import('./bench.js');
    await runBench({ setLevel: async (l) => { await setLevel(l); }, levels: LEVELS, startedAt: 0 });
  }
}

window.addEventListener('beforeunload', () => { prefs.view = S.view; savePrefs(); });
