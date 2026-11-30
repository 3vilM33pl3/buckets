// The map's zoom levels, each answering a different question with its own
// picture. Coarse to fine:
//
//   flow         Where is work stuck? Buckets in delivery order with their
//                queue of open work, the open chains between them, and a
//                ranked list of the buckets holding the most people up.
//                (Someone who runs delivery.)
//   groups       How is the work organised? Holders as overlapping regions
//                (the semilattice). Drawn by map.js. (A lead looking at a
//                discipline or a place.)
//   connections  One bucket: who it waits on, who depends on it, and the
//                people to talk to. Second-hand dependants fade out at the
//                edges. (Someone doing the work.)
//   files        One bucket's files: which were delivered to whom and at
//                which commit, which changed since, who holds the locks, and
//                which files came in from upstream. (Whoever integrates.)

import { esc, ago, avatar, kindColor, fileKind, splitPath } from './util.js';
import { icon } from './icons.js';
import { STATE, stateOf, stepDots } from './map.js';

const OPEN = new Set(['pending', 'working', 'blocked']);
const short = (s, n) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
const who = (p) => (p ? p.split('@')[0] : '');
const worker = (e) => e.fromBucketId || e.bucketId;
const extrinsic = (e) => e.fromBucketId && e.fromBucketId !== e.bucketId;

// ------------------------------------------------------------ analysis

/** Open work per bucket and how many buckets it holds up. */
export function pressure(m, board) {
  const exps = board.expectations;
  const ids = board.buckets.map((b) => b.id);
  // Who waits on whom through work that is not met yet.
  const waitsOn = new Map(ids.map((id) => [id, new Set()])); // consumer -> producers
  const heldUp = new Map(ids.map((id) => [id, new Set()])); // producer -> consumers
  for (const e of exps) {
    if (!extrinsic(e) || stateOf(e) === 'met') continue;
    waitsOn.get(e.bucketId)?.add(e.fromBucketId);
    heldUp.get(e.fromBucketId)?.add(e.bucketId);
    // Waiting on a bucket inside a holder holds up the holder too.
    for (const h of m.ancestors(e.bucketId)) heldUp.get(e.fromBucketId)?.add(h);
  }
  const downstream = (id) => {
    const out = new Set(); const stack = [...(heldUp.get(id) || [])];
    while (stack.length) { const x = stack.pop(); if (out.has(x) || x === id) continue; out.add(x); stack.push(...(heldUp.get(x) || [])); }
    return out;
  };
  const now = Date.now();
  const rows = ids.map((id) => {
    const toDeliver = exps.filter((e) => worker(e) === id && OPEN.has(stateOf(e)));
    const toReview = exps.filter((e) => e.bucketId === id && extrinsic(e) && stateOf(e) === 'delivered');
    const blocked = toDeliver.filter((e) => stateOf(e) === 'blocked');
    const impact = new Set([...downstream(id)].filter((x) => !m.isHolder(x)));
    const oldest = toDeliver.length ? Math.max(...toDeliver.map((e) => now - new Date(e.createdAt).getTime())) : 0;
    const askers = [...new Set(toDeliver.map((e) => e.createdBy).filter(Boolean))];
    const score = (toDeliver.length + toReview.length) * (1 + impact.size) + blocked.length * 4;
    return { id, toDeliver, toReview, blocked, impact, oldest, askers, score };
  });
  return { rows: new Map(rows.map((r) => [r.id, r])), ranked: rows.filter((r) => r.score > 0).sort((a, b) => b.score - a.score), waitsOn, heldUp };
}

/** The longest chain of open work ending anywhere: the critical path. */
function criticalPath(m, board) {
  const open = board.expectations.filter((e) => extrinsic(e) && stateOf(e) !== 'met');
  const succ = new Map();
  for (const e of open) {
    if (!succ.has(e.fromBucketId)) succ.set(e.fromBucketId, []);
    succ.get(e.fromBucketId).push(e);
  }
  const memo = new Map();
  const longest = (id, seen = new Set()) => {
    if (memo.has(id)) return memo.get(id);
    if (seen.has(id)) return [];
    seen.add(id);
    let best = [];
    for (const e of succ.get(id) || []) {
      const rest = longest(e.bucketId, seen);
      if (rest.length + 1 > best.length) best = [e, ...rest];
    }
    seen.delete(id);
    memo.set(id, best);
    return best;
  };
  let path = [];
  for (const id of succ.keys()) { const p = longest(id); if (p.length > path.length) path = p; }
  return new Set(path.map((e) => e.id));
}

// ------------------------------------------------------------ flow

export function flowHTML(model, ctx) {
  let m = model;
  const { board } = ctx;
  const P = pressure(m, board);
  const crit = criticalPath(m, board);
  // Buckets that take part in any expectation, in delivery order.
  const involved = new Set(board.expectations.flatMap((e) => [e.bucketId, e.fromBucketId]).filter(Boolean));
  const ids = board.buckets.map((b) => b.id).filter((id) => involved.has(id) || !m.isHolder(id));
  // Delivery order on the expectations as they are (a holder is one node here),
  // longest path from where work starts; cycles keep their earlier rank.
  const rank = new Map(ids.map((id) => [id, 0]));
  const links = board.expectations.filter((e) => extrinsic(e) && rank.has(e.fromBucketId) && rank.has(e.bucketId));
  for (let pass = 0; pass < ids.length; pass++) {
    let moved = false;
    for (const e of links) {
      if (rank.get(e.bucketId) < rank.get(e.fromBucketId) + 1 && rank.get(e.fromBucketId) + 1 < ids.length) {
        rank.set(e.bucketId, rank.get(e.fromBucketId) + 1); moved = true;
      }
    }
    if (!moved) break;
  }
  m = { ...m, rank };
  const ranks = [...new Set(ids.map((id) => rank.get(id)))].sort((a, b) => a - b);
  const W = 232; const H = 76; const GX = 150; const GY = 22; const X0 = 40; const Y0 = 70;
  const nodes = new Map();
  const maxScore = Math.max(1, ...[...P.rows.values()].map((r) => r.score));
  let height = 0;
  ranks.forEach((r, ci) => {
    const col = ids.filter((id) => Math.round(m.rank.get(id)) === r)
      .sort((a, b) => P.rows.get(b).score - P.rows.get(a).score || m.byId.get(a).name.localeCompare(m.byId.get(b).name));
    col.forEach((id, i) => {
      nodes.set(id, { id, x: X0 + ci * (W + GX), y: Y0 + i * (H + GY), w: W, h: H });
      height = Math.max(height, Y0 + (i + 1) * (H + GY));
    });
  });
  const width = X0 + ranks.length * (W + GX);

  // Edges: open work only, merged per pair; the critical chain glows.
  const pairs = new Map();
  for (const e of board.expectations) {
    if (!extrinsic(e) || stateOf(e) === 'met' || !nodes.has(e.fromBucketId) || !nodes.has(e.bucketId)) continue;
    const k = `${e.fromBucketId}>${e.bucketId}`;
    if (!pairs.has(k)) pairs.set(k, { s: e.fromBucketId, t: e.bucketId, list: [] });
    pairs.get(k).list.push(e);
  }
  const edges = [...pairs.values()].map((p) => {
    const S = nodes.get(p.s); const T = nodes.get(p.t);
    const fwd = S.x < T.x;
    const a = { x: fwd ? S.x + S.w : S.x, y: S.y + S.h / 2 }; const b = { x: fwd ? T.x : T.x + T.w, y: T.y + T.h / 2 };
    const dx = Math.max(60, Math.abs(b.x - a.x) * 0.5) * (fwd ? 1 : -1);
    const st = p.list.some((e) => stateOf(e) === 'blocked') ? 'blocked' : p.list.some((e) => stateOf(e) === 'pending') ? 'pending' : p.list.some((e) => stateOf(e) === 'working') ? 'working' : 'delivered';
    const hot = p.list.some((e) => crit.has(e.id));
    const sel = ctx.selected && (p.s === ctx.selected || p.t === ctx.selected);
    const dim = ctx.selected && !sel;
    const d = `M${a.x},${a.y} C${a.x + dx},${a.y} ${b.x - dx},${b.y} ${b.x},${b.y}`;
    return `${hot && !dim ? `<path d="${d}" class="flow-glow" stroke-width="${10 + p.list.length * 2.2}"/>` : ''}<path d="${d}" class="flow-edge ${st} ${hot ? 'crit' : ''} ${dim ? 'dim' : ''}" stroke="${STATE[st].color}" stroke-width="${2 + p.list.length * 2.2}" marker-end="url(#fmk-${st})"><title>${esc(p.list.map((e) => `${e.description} · ${STATE[stateOf(e)].long}`).join('\n'))}</title></path>`;
  }).join('');
  const markers = Object.entries(STATE).map(([k, s]) => `<marker id="fmk-${k}" viewBox="0 0 10 10" refX="7" refY="5" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto"><path d="M1,1 L9,5 L1,9 z" fill="${s.color}"/></marker>`).join('');

  const top = new Set(P.ranked.slice(0, 3).map((r) => r.id));
  const cards = [...nodes.values()].map((n) => {
    const r = P.rows.get(n.id); const b = m.byId.get(n.id);
    const heat = r.score / maxScore;
    const seg = (list, cls) => list.map(() => `<i class="${cls}"></i>`).join('');
    const pend = r.toDeliver.filter((e) => stateOf(e) === 'pending'); const work = r.toDeliver.filter((e) => stateOf(e) === 'working');
    const dots = m.directHolders(n.id).map((h) => `<span class="mdot" style="--c:${m.colors[h]}" title="in ${esc(m.byId.get(h).name)}"></span>`).join('');
    const quiet = !r.toDeliver.length && !r.toReview.length;
    return `<div class="flow-card ${top.has(n.id) ? 'hot' : ''} ${quiet ? 'quiet' : ''} ${ctx.selected === n.id ? 'sel' : ''} ${ctx.selected && ctx.selected !== n.id && !P.heldUp.get(ctx.selected)?.has(n.id) && !P.waitsOn.get(ctx.selected)?.has(n.id) ? 'dim' : ''}"
        style="left:${n.x}px;top:${n.y}px;width:${n.w}px;height:${n.h}px;--heat:${heat.toFixed(2)};--c:${m.colors[n.id]}" data-act="map-select" data-id="${n.id}">
      <div class="row"><span class="dot" style="--c:${m.colors[n.id]}"></span><b class="ellipsis grow">${esc(b.name)}</b>${dots}</div>
      <div class="queue" title="${r.toDeliver.length} to deliver, ${r.toReview.length} to check">${seg(r.blocked, 'blocked')}${seg(pend, 'pending')}${seg(work, 'working')}${seg(r.toReview, 'review')}${quiet ? '<span class="faint">nothing open</span>' : ''}</div>
      <div class="meta">${[r.toDeliver.length ? `${r.toDeliver.length} to deliver` : '', r.toReview.length ? `${r.toReview.length} to check` : '', r.oldest > 0 ? `oldest ${ago(new Date(Date.now() - r.oldest).toISOString()).replace(' ago', '')}` : '', r.impact.size ? `<b>${r.impact.size}</b> waiting` : ''].filter(Boolean).join(' · ')}</div>
      ${top.has(n.id) ? `<span class="hot-tag">${icon('alert', 'sm')}Bottleneck</span>` : ''}
    </div>`;
  }).join('');
  const heads = ranks.map((r, ci) => `<div class="col-head" style="left:${X0 + ci * (W + GX)}px;top:34px">${ci === 0 ? 'Starts here' : ci === ranks.length - 1 ? 'Ends here' : `Step ${ci + 1}`}</div>`).join('');

  // Totals and the ranked list.
  const all = board.expectations;
  const open = all.filter((e) => OPEN.has(stateOf(e)));
  const oldest = open.length ? Math.max(...open.map((e) => Date.now() - new Date(e.createdAt).getTime())) : 0;
  const totals = `<div class="flow-totals">
    <div><b>${open.length}</b><span>open</span></div>
    <div class="bad"><b>${all.filter((e) => stateOf(e) === 'blocked').length}</b><span>blocked</span></div>
    <div class="ok"><b>${all.filter((e) => stateOf(e) === 'delivered').length}</b><span>waiting to be checked</span></div>
    <div><b>${crit.size}</b><span>longest open chain</span></div>
    <div><b>${oldest ? ago(new Date(Date.now() - oldest).toISOString()).replace(' ago', '') : '–'}</b><span>oldest open</span></div>
  </div>`;
  const list = P.ranked.slice(0, 7).map((r, i) => {
    const b = m.byId.get(r.id);
    const held = [...r.impact].filter((x) => !m.isHolder(x) || m.byId.get(x)).map((x) => m.byId.get(x).name);
    return `<button class="stuck ${ctx.selected === r.id ? 'on' : ''}" data-act="map-select" data-id="${r.id}">
      <span class="rank">${i + 1}</span>
      <div class="grow"><div class="row"><span class="dot" style="--c:${m.colors[r.id]}"></span><b>${esc(b.name)}</b>${r.blocked.length ? `<span class="state-pill blocked">${r.blocked.length} blocked</span>` : ''}</div>
        <div class="faint">${r.toDeliver.length} to deliver${r.toReview.length ? ` · ${r.toReview.length} to check` : ''}${r.oldest ? ` · oldest ${ago(new Date(Date.now() - r.oldest).toISOString()).replace(' ago', '')}` : ''}</div>
        ${held.length ? `<div class="held">holds up ${esc(short(held.join(', '), 60))}</div>` : ''}
        ${r.askers.length ? `<div class="askers">${r.askers.slice(0, 4).map((p) => avatar(p)).join('')}<span class="faint">asked</span></div>` : ''}
      </div></button>`;
  }).join('') || '<div class="faint pad">Nothing is stuck.</div>';
  return `<div class="flow-wrap">
    <div class="flow-main">${totals}
      <div class="flow-canvas" data-scroll="flow"><div class="flow-world" style="width:${width}px;height:${height + 30}px">${heads}
        <svg class="map-svg" width="${width}" height="${height + 30}"><defs>${markers}</defs>${edges}</svg>${cards}</div></div>
      <div class="flow-key"><span><i class="blocked"></i>blocked</span><span><i class="pending"></i>asked</span><span><i class="working"></i>in progress</span><span><i class="review"></i>delivered, to check</span><span><svg width="26" height="8"><line x1="0" y1="4" x2="26" y2="4" class="crit-key"/></svg>longest open chain</span><span class="faint">Line thickness: open requests between two buckets</span></div>
    </div>
    <aside class="flow-side"><div class="section-label">Where work is stuck</div><div class="faint" style="font-size:12px;margin:-4px 0 6px">Open work times the buckets waiting on it.</div>${list}</aside>
  </div>`;
}

// ------------------------------------------------------------ connections

export function pickCenter(m, board, selected, mine) {
  if (selected && m.byId.has(selected)) return selected;
  const firstMine = [...(mine || [])].find((id) => m.byId.has(id) && !m.isHolder(id));
  if (firstMine) return firstMine;
  // The work bucket with the most open connections.
  // Prefer one that both waits on others and has others waiting on it.
  const up = new Map(); const down = new Map();
  for (const e of board.expectations) {
    if (!extrinsic(e)) continue;
    up.set(e.bucketId, (up.get(e.bucketId) || 0) + 1);
    down.set(e.fromBucketId, (down.get(e.fromBucketId) || 0) + 1);
  }
  const score = (id) => (up.get(id) || 0) * (down.get(id) || 0) * 10 + (up.get(id) || 0) + (down.get(id) || 0);
  return board.buckets.map((b) => b.id).filter((id) => !m.isHolder(id)).sort((a, b) => score(b) - score(a))[0] || board.buckets[0]?.id;
}

export function connectionsHTML(m, ctx) {
  const { board } = ctx;
  const X = pickCenter(m, board, ctx.selected, ctx.mine);
  if (!X) return '';
  const b = m.byId.get(X);
  const exps = board.expectations;
  const inside = (id) => id === X || m.ancestors(X).has(id);
  // What X waits on (also through the holders it is in), and who waits on X.
  const upstream = exps.filter((e) => extrinsic(e) && inside(e.bucketId) && e.fromBucketId !== X);
  const downstream = exps.filter((e) => extrinsic(e) && e.fromBucketId === X);
  const own = exps.filter((e) => e.bucketId === X && !extrinsic(e));
  const order = { blocked: 0, delivered: 1, working: 2, pending: 3, met: 4 };
  const sort = (a, c) => order[stateOf(a)] - order[stateOf(c)];
  upstream.sort(sort); downstream.sort(sort);
  // Second-hand: who waits on X's consumers, and what X's producers wait on.
  const further = (e) => exps.filter((f) => extrinsic(f) && f.fromBucketId === e.bucketId && stateOf(f) !== 'met').map((f) => f.bucketId);
  const before = (e) => exps.filter((f) => extrinsic(f) && f.bucketId === e.fromBucketId && stateOf(f) !== 'met').map((f) => f.fromBucketId);
  const chip = (id, cls = '') => `<button class="mini ${cls}" data-act="map-select" data-id="${id}"><span class="dot" style="--c:${m.colors[id]}"></span>${esc(m.byId.get(id).name)}</button>`;
  const expCard = (e, side) => {
    const st = stateOf(e);
    const peer = side === 'in' ? e.fromBucketId : e.bucketId;
    const via = side === 'in' && e.bucketId !== X ? `<span class="via">for ${esc(m.byId.get(e.bucketId).name)}, which holds ${esc(b.name)}</span>` : '';
    const person = side === 'out' ? e.createdBy : (e.deliveredBy || null);
    const personLine = side === 'out' ? (person ? `${avatar(person)}<span>${esc(who(person))} asked ${ago(e.createdAt)}</span>` : `<span>asked ${ago(e.createdAt)}</span>`)
      : (e.deliveredBy ? `${avatar(e.deliveredBy)}<span>${esc(who(e.deliveredBy))} delivered ${ago(e.deliveredAt)}</span>` : `<span>you asked ${ago(e.createdAt)}${e.createdBy ? ` (${esc(who(e.createdBy))})` : ''}</span>`);
    const more = side === 'out' ? [...new Set(further(e))].filter((id) => id !== X) : [...new Set(before(e))].filter((id) => id !== X);
    return `<div class="crow ${side} ${st}">
      ${side === 'in' ? `<div class="ring2">${more.map((id) => chip(id, 'far')).join('')}</div><div class="peer">${chip(peer)}</div>` : ''}
      <button class="ccard ${st}" data-act="map-exp" data-ids="${e.id}" style="--c:${STATE[st].color}">
        <div class="t">${esc(e.description)}</div>
        <div class="row">${stepDots(e)}<span class="st">${st === 'delivered' ? (side === 'in' ? 'Delivered, check it' : 'Delivered, waiting for them') : STATE[st].long}</span></div>
        <div class="p">${personLine}</div>${via}${st === 'blocked' && e.note ? `<div class="note">${icon('alert', 'sm')}${esc(e.note)}</div>` : ''}
      </button>
      ${side === 'out' ? `<div class="peer">${chip(peer)}</div><div class="ring2">${more.length ? `<span class="faint">then</span>${more.map((id) => chip(id, 'far')).join('')}` : ''}</div>` : ''}
    </div>`;
  };
  // People to talk to, and why.
  const people = new Map();
  const add = (p, why) => { if (!p) return; const k = who(p); if (!people.has(k)) people.set(k, { p, why: [] }); people.get(k).why.push(why); };
  for (const e of downstream) if (stateOf(e) !== 'met') add(e.createdBy, `asked for “${short(e.description, 34)}” for ${m.byId.get(e.bucketId).name}`);
  for (const e of upstream) if (stateOf(e) === 'delivered') add(e.deliveredBy, `delivered “${short(e.description, 34)}”, check it`);
  for (const l of board.locks.filter((l) => l.bucketId === X && !l.mine)) add(l.owner, `holds the lock on ${l.path.split('/').pop()}`);
  for (const e of upstream) if (OPEN.has(stateOf(e))) add(e.createdBy, `asked ${m.byId.get(e.fromBucketId).name} for “${short(e.description, 30)}”`);
  const changes = b.changes.added + b.changes.modified + b.changes.deleted;
  const center = `<div class="center-card" style="--c:${m.colors[X]}">
      <div class="row"><span class="dot big" style="--c:${m.colors[X]}"></span><h2 class="grow">${esc(b.name)}</h2><button class="btn sm" data-act="open-bucket" data-id="${X}">Open ${icon('arrowRight', 'sm')}</button></div>
      <div class="in">${m.directHolders(X).map((h) => `<span class="tagc" style="--c:${m.colors[h]}">${esc(m.byId.get(h).name)}</span>`).join('') || '<span class="faint">top level</span>'}</div>
      <div class="nums"><div><b>${upstream.filter((e) => stateOf(e) !== 'met').length}</b><span>waiting on</span></div><div><b>${downstream.filter((e) => stateOf(e) !== 'met').length}</b><span>depend on it</span></div><div><b>${changes}</b><span>uncommitted</span></div><div><b>${board.locks.filter((l) => l.bucketId === X).length}</b><span>locks</span></div></div>
      ${own.length ? `<div class="own-list">${own.map((e) => `<div class="row">${icon('flag', 'sm')}<span class="grow ellipsis">${esc(e.description)}</span><span class="state-pill ${stateOf(e)}">${STATE[stateOf(e)].label}</span></div>`).join('')}</div>` : ''}
    </div>`;
  const others = board.buckets.filter((x) => x.id !== X && !m.isHolder(x.id)).map((x) => `<option value="${x.id}">${esc(x.name)}</option>`).join('');
  return `<div class="conn">
    <div class="conn-head"><span class="faint">Centred on</span><select class="input sm" data-act="map-center"><option value="${X}">${esc(b.name)}</option>${others}</select>
      <span class="faint">Click any bucket to centre on it.</span></div>
    <div class="conn-grid">
      <div class="conn-col">
        <div class="section-label">${esc(b.name)} is waiting on <span class="n">${upstream.length}</span></div>
        ${upstream.map((e) => expCard(e, 'in')).join('') || '<div class="empty-box">Not waiting on anyone.</div>'}
      </div>
      <div class="conn-mid">${center}
        <div class="section-label">People to talk to <span class="n">${people.size}</span></div>
        <div class="people">${[...people.values()].map((x) => `<div class="person">${avatar(x.p)}<div class="grow"><b>${esc(who(x.p))}</b>${x.why.slice(0, 3).map((w) => `<div class="faint">${esc(w)}</div>`).join('')}</div></div>`).join('') || '<div class="faint pad">Nobody is waiting on anything here.</div>'}</div>
      </div>
      <div class="conn-col">
        <div class="section-label">Depend on ${esc(b.name)} <span class="n">${downstream.length}</span></div>
        ${downstream.map((e) => expCard(e, 'out')).join('') || '<div class="empty-box">Nobody depends on it yet.</div>'}
      </div>
    </div>
  </div>`;
}

// ------------------------------------------------------------ files

export function filesHTML(m, ctx) {
  const { board } = ctx;
  const X = pickCenter(m, board, ctx.selected, ctx.mine);
  if (!X) return '';
  const b = m.byId.get(X);
  const files = ctx.files?.[X];
  if (!files) return `<div class="loading"><div class="spinner"></div>Reading files…</div>`;
  const out = board.expectations.filter((e) => worker(e) === X);
  const incoming = board.expectations.filter((e) => e.bucketId === X && extrinsic(e) && e.deliveredFiles?.length);
  const manifest = (bucket, commit) => ctx.manifests?.get(`${bucket}|${commit || ''}`);
  const thumbOf = (bucket, path, hash) => ctx.thumbs?.get(`${bucket}|${path}|${hash}`);
  const sentTo = new Map(); // path -> [{e, changed}]
  for (const e of out) {
    const man = e.deliveredCommitId ? manifest(X, e.deliveredCommitId) : null;
    for (const p of e.deliveredFiles || []) {
      const now = files.find((f) => f.path === p);
      const then = man?.find((x) => x.path === p)?.hash;
      const changed = !!(now && then && (now.hash || now.committedHash) !== then);
      if (!sentTo.has(p)) sentTo.set(p, []);
      sentTo.get(p).push({ e, changed });
    }
  }
  const rowH = 46; const top = 56;
  const order = [...files].sort((a, c) => (sentTo.has(c.path) ? 1 : 0) - (sentTo.has(a.path) ? 1 : 0) || a.path.localeCompare(c.path));
  const rows = order.map((f, i) => {
    const [dir, name] = splitPath(f.path);
    const url = thumbOf(X, f.path, f.hash || f.committedHash);
    const sent = sentTo.get(f.path) || [];
    const changed = sent.some((s) => s.changed);
    return `<div class="frow ${sent.length ? 'sent' : ''}" style="top:${top + i * rowH}px" data-act="map-file" data-id="${X}" data-path="${esc(f.path)}">
      <span class="fth" style="--k:${kindColor(f.path)}">${url ? `<img src="${url}" alt="">` : `<em>${esc((f.path.split('.').pop() || '').toUpperCase())}</em>`}</span>
      <div class="grow"><div class="ellipsis"><b>${esc(name)}</b></div><div class="faint ellipsis">${esc(dir || '/')}${f.status !== 'committed' ? ` · <span class="fs ${f.status}">${f.status}</span>` : ''}</div></div>
      ${f.lock ? `<span class="flock" title="Locked by ${esc(f.lock.owner)}">${icon('lock', 'sm')}${avatar(f.lock.owner)}</span>` : ''}
      ${changed ? `<span class="state-pill pending" title="Changed since it was delivered">changed since</span>` : sent.length ? `<span class="state-pill delivered">sent</span>` : ''}
    </div>`;
  }).join('');
  const listH = top + order.length * rowH + 10;
  // Right: where the files went. Left: what came in.
  const outCards = out.filter((e) => extrinsic(e)).sort((a, c) => (c.deliveredFiles?.length || 0) - (a.deliveredFiles?.length || 0));
  const cardH = 92; const gap = 14;
  const outPos = outCards.map((e, i) => ({ e, y: top + i * (cardH + gap) }));
  const inPos = incoming.map((e, i) => ({ e, y: top + i * (cardH + 40 + gap) }));
  const H = Math.max(listH, top + outPos.length * (cardH + gap), top + inPos.length * (cardH + 40 + gap)) + 20;
  const LX = 0; const LW = 300; const MX = 380; const MW = 420; const RX = 880; const RW = 300; const W = RX + RW + 20;
  const lines = [];
  outPos.forEach(({ e, y }) => {
    for (const p of e.deliveredFiles || []) {
      const i = order.findIndex((f) => f.path === p);
      if (i < 0) continue;
      const y1 = top + i * rowH + rowH / 2 - 3; const y2 = y + 28;
      const s = sentTo.get(p).find((x) => x.e === e);
      lines.push(`<path d="M${MX + MW},${y1} C${MX + MW + 50},${y1} ${RX - 50},${y2} ${RX},${y2}" class="fline ${s?.changed ? 'changed' : stateOf(e)}" stroke="${s?.changed ? 'var(--st-pending)' : STATE[stateOf(e)].color}"/>`);
    }
  });
  inPos.forEach(({ y }) => lines.push(`<path d="M${LX + LW},${y + 28} C${LX + LW + 40},${y + 28} ${MX - 40},${top - 20} ${MX},${top - 20}" class="fline in" stroke="var(--border-strong)"/>`));
  const outHTML = outPos.map(({ e, y }) => {
    const st = stateOf(e);
    const n = e.deliveredFiles?.length || 0;
    return `<button class="fcard ${st}" style="left:${RX}px;top:${y}px;width:${RW}px;height:${cardH}px;--c:${STATE[st].color}" data-act="map-exp" data-ids="${e.id}">
      <div class="row"><span class="dot" style="--c:${m.colors[e.bucketId]}"></span><b class="grow ellipsis">${esc(m.byId.get(e.bucketId).name)}</b><span class="state-pill ${st}">${STATE[st].label}</span></div>
      <div class="ellipsis">${esc(e.description)}</div>
      <div class="faint">${n ? `${n} file${n === 1 ? '' : 's'} at <span class="mono">${(e.deliveredCommitId || '').slice(0, 7)}</span>` : 'no files attached yet'}${e.createdBy ? ` · ${esc(who(e.createdBy))} asked` : ''}</div>
    </button>`;
  }).join('');
  const inHTML = inPos.map(({ e, y }) => {
    const st = stateOf(e);
    const man = manifest(e.fromBucketId, e.deliveredCommitId);
    const th = (e.deliveredFiles || []).slice(0, 4).map((p) => {
      const h = man?.find((x) => x.path === p)?.hash;
      const url = h ? thumbOf(e.fromBucketId, p, h) : null;
      return `<span class="fth sm" style="--k:${kindColor(p)}" title="${esc(p)}">${url ? `<img src="${url}" alt="">` : `<em>${esc((p.split('.').pop() || '').toUpperCase())}</em>`}</span>`;
    }).join('');
    return `<button class="fcard in ${st}" style="left:${LX}px;top:${y}px;width:${LW}px;height:${cardH + 40}px;--c:${STATE[st].color}" data-act="map-exp" data-ids="${e.id}">
      <div class="row"><span class="dot" style="--c:${m.colors[e.fromBucketId]}"></span><b class="grow ellipsis">from ${esc(m.byId.get(e.fromBucketId).name)}</b><span class="state-pill ${st}">${STATE[st].label}</span></div>
      <div class="ellipsis">${esc(e.description)}</div><div class="ths">${th}</div>
      <div class="faint">at <span class="mono">${(e.deliveredCommitId || '').slice(0, 7)}</span>${e.deliveredBy ? ` · ${esc(who(e.deliveredBy))}` : ''}</div>
    </button>`;
  }).join('');
  const sentCount = [...sentTo.keys()].length;
  const changedCount = [...sentTo.values()].filter((l) => l.some((s) => s.changed)).length;
  return `<div class="files-view">
    <div class="conn-head"><span class="faint">Files of</span><select class="input sm" data-act="map-center"><option value="${X}">${esc(b.name)}</option>${board.buckets.filter((x) => x.id !== X && !m.isHolder(x.id)).map((x) => `<option value="${x.id}">${esc(x.name)}</option>`).join('')}</select>
      <span class="faint">${files.length} files · ${sentCount} delivered${changedCount ? ` · <b class="warn-t">${changedCount} changed since delivery</b>` : ''} · ${files.filter((f) => f.lock).length} locked · ${files.filter((f) => f.status !== 'committed').length} uncommitted</span></div>
    <div class="files-world" style="width:${W}px;height:${H}px">
      <div class="fcol-head" style="left:${LX}px">Came in from upstream</div>
      <div class="fcol-head" style="left:${MX}px"><span class="dot" style="--c:${m.colors[X]}"></span>${esc(b.name)}</div>
      <div class="fcol-head" style="left:${RX}px">Went to</div>
      <svg class="map-svg" width="${W}" height="${H}">${lines.join('')}</svg>
      ${inHTML || `<div class="empty-box" style="position:absolute;left:${LX}px;top:${top}px;width:${LW}px">Nothing delivered to ${esc(b.name)} with files.</div>`}
      <div class="fbox" style="left:${MX}px;top:${top - 34}px;width:${MW}px;height:${listH - top + 40}px"></div>
      <div class="flist" style="left:${MX}px;width:${MW}px">${rows || `<div class="faint pad" style="position:absolute;top:${top}px">No files.</div>`}</div>
      ${outHTML || `<div class="empty-box" style="position:absolute;left:${RX}px;top:${top}px;width:${RW}px">Nothing expected from ${esc(b.name)} by other buckets.</div>`}
    </div>
  </div>`;
}

/** Manifests and thumbnails the files view needs, as [bucket, commit] and [bucket, path, hash]. */
export function filesNeeds(m, ctx) {
  const X = pickCenter(m, ctx.board, ctx.selected, ctx.mine);
  const man = []; const th = [];
  if (!X) return { man, th };
  for (const e of ctx.board.expectations) {
    if (worker(e) === X && e.deliveredCommitId) man.push([X, e.deliveredCommitId]);
    if (e.bucketId === X && extrinsic(e) && e.deliveredCommitId) man.push([e.fromBucketId, e.deliveredCommitId, e.deliveredFiles]);
  }
  for (const f of ctx.files?.[X] || []) if (fileKind(f.path) === 'image') th.push([X, f.path, f.hash || f.committedHash, f.status === 'deleted' ? 'object' : 'working']);
  return { man, th, X };
}
