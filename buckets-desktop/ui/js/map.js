// The expectation map: who needs what from whom.
//
// Buckets can hold buckets, and one bucket can sit in several holders at once,
// so membership is a semilattice (Alexander, "A City is Not a Tree"), not a
// tree. Holders are drawn as overlapping regions: holders of one kind (say,
// disciplines) become columns, holders of another kind (places) become rows,
// and a bucket sits where its holders cross. Until any bucket holds another,
// the map is a plain flow from left to right.
//
// Semantic zoom changes what is drawn, not just how big it is:
//   overview      holders fold into one shape each, arrows merge with counts
//   buckets       every bucket, arrows labelled with what is expected
//   expectations  every arrow opens into a card (asked by, steps)
//   files         buckets open into their files; arrows start at the files
// A Group by lens shows one kind of holder at a time, which makes the
// semilattice a tree; other memberships stay visible as "also in" tags.

import { esc, ago, splitPath, kindColor } from './util.js';
import { icon } from './icons.js';

export const LEVELS = ['flow', 'groups', 'connections', 'files'];
export const LEVEL_LABEL = { flow: 'Flow', groups: 'Groups', connections: 'Connections', files: 'Files' };
export const LEVEL_HINT = {
  flow: 'Where work is stuck',
  groups: 'How buckets overlap',
  connections: 'One bucket and its people',
  files: 'What went where',
};
/** Older saved levels. */
export const LEVEL_ALIAS = { overview: 'flow', buckets: 'groups', expectations: 'connections' };

export const STATE = {
  pending: { label: 'Asked', long: 'Pending', color: 'var(--st-pending)', dash: '6 5', icon: 'clock' },
  working: { label: 'In progress', long: 'In progress', color: 'var(--st-working)', dash: '', icon: 'refresh' },
  delivered: { label: 'Delivered', long: 'Delivered, check it', color: 'var(--st-delivered)', dash: '', icon: 'checkCircle' },
  met: { label: 'Met', long: 'Met', color: 'var(--st-met)', dash: '', icon: 'check' },
  blocked: { label: 'Blocked', long: 'Blocked', color: 'var(--st-blocked)', dash: '5 4', icon: 'alert' },
};
export const stateOf = (e) => (STATE[e.status] ? e.status : (e.delivered ? 'delivered' : 'pending'));
const STEP_INDEX = { pending: 0, blocked: 0, working: 1, delivered: 2, met: 3 };
export const stepIndex = (e) => STEP_INDEX[stateOf(e)] ?? 0;

const HOLDER_COLORS = ['#4ea1ff', '#3fbf7f', '#f0a43a', '#f2709c', '#a78bfa', '#2dd4bf', '#e3c34a', '#ff8a65', '#7dd3fc', '#c084fc'];
const LEAF_COLORS = ['#f0a43a', '#a78bfa', '#2dd4bf', '#f2709c', '#7dd3fc', '#e3c34a', '#ff8a65', '#4ea1ff', '#3fbf7f'];

// ------------------------------------------------------------ the semilattice

/** Everything the map needs to know about how buckets hold each other. */
export function derive(board) {
  const byId = new Map(board.buckets.map((b) => [b.id, b]));
  const ids = board.buckets.map((b) => b.id);
  const members = new Map(); // holder -> Set(direct members)
  const holdersOf = new Map(); // member -> Set(direct holders)
  for (const { holderId, memberId } of board.memberships || []) {
    if (!byId.has(holderId) || !byId.has(memberId)) continue;
    if (!members.has(holderId)) members.set(holderId, new Set());
    members.get(holderId).add(memberId);
    if (!holdersOf.has(memberId)) holdersOf.set(memberId, new Set());
    holdersOf.get(memberId).add(holderId);
  }
  const isHolder = (id) => (members.get(id)?.size ?? 0) > 0;
  const leafMemo = new Map();
  const leavesOf = (id, seen = new Set()) => {
    if (leafMemo.has(id)) return leafMemo.get(id);
    let out;
    if (!isHolder(id)) out = new Set([id]);
    else {
      out = new Set();
      seen.add(id);
      for (const m of members.get(id)) if (!seen.has(m)) for (const l of leavesOf(m, seen)) out.add(l);
    }
    leafMemo.set(id, out);
    return out;
  };
  const ancMemo = new Map();
  const ancestors = (id) => {
    if (ancMemo.has(id)) return ancMemo.get(id);
    const out = new Set();
    const stack = [...(holdersOf.get(id) || [])];
    while (stack.length) {
      const h = stack.pop();
      if (out.has(h)) continue;
      out.add(h);
      stack.push(...(holdersOf.get(h) || []));
    }
    ancMemo.set(id, out);
    return out;
  };
  const holders = ids.filter(isHolder);
  const leaves = ids.filter((id) => !isHolder(id));
  for (const h of holders) leavesOf(h);
  const flat = holders.length === 0;

  // Flow rank: producers before consumers (longest path from a source).
  const worker = (e) => e.fromBucketId || e.bucketId;
  const out = new Map(ids.map((id) => [id, new Set()]));
  const indeg = new Map(ids.map((id) => [id, 0]));
  const leafRep = (id) => (isHolder(id) ? [...leavesOf(id)] : [id]);
  for (const e of board.expectations) {
    if (!e.fromBucketId || e.fromBucketId === e.bucketId) continue;
    for (const a of leafRep(e.fromBucketId)) for (const b of leafRep(e.bucketId)) {
      if (a !== b && out.has(a) && !out.get(a).has(b)) { out.get(a).add(b); indeg.set(b, indeg.get(b) + 1); }
    }
  }
  const rank = new Map(ids.map((id) => [id, 0]));
  const queue = ids.filter((id) => indeg.get(id) === 0);
  const done = new Set();
  while (queue.length) {
    const id = queue.shift(); done.add(id);
    for (const n of out.get(id)) {
      rank.set(n, Math.max(rank.get(n), rank.get(id) + 1));
      indeg.set(n, indeg.get(n) - 1);
      if (indeg.get(n) === 0) queue.push(n);
    }
  }
  for (const h of holders) {
    const ls = [...leavesOf(h)];
    rank.set(h, ls.length ? ls.reduce((s, l) => s + rank.get(l), 0) / ls.length : 0);
  }

  // Colours: holders get their own; a work bucket takes the colour of its
  // first discipline-like holder (so texture work reads blue everywhere).
  const kindOrder = (id) => { const k = byId.get(id).kind; return k === 'discipline' ? 0 : k ? 1 : 2; };
  const holderOrder = [...holders].sort((a, b) => kindOrder(a) - kindOrder(b) || ids.indexOf(a) - ids.indexOf(b));
  const colors = {};
  holderOrder.forEach((h, i) => { colors[h] = HOLDER_COLORS[i % HOLDER_COLORS.length]; });
  let free = 0;
  const topLeaves = leaves.filter((l) => !holdersOf.get(l)?.size).sort((a, b) => rank.get(a) - rank.get(b));
  for (const l of topLeaves) colors[l] = LEAF_COLORS[free++ % LEAF_COLORS.length];
  for (const l of leaves) {
    if (colors[l]) continue;
    const hs = [...ancestors(l)].sort((a, b) => kindOrder(a) - kindOrder(b) || holderOrder.indexOf(a) - holderOrder.indexOf(b));
    colors[l] = colors[hs[0]] || LEAF_COLORS[free++ % LEAF_COLORS.length];
  }
  const kinds = [...new Set(holders.map((h) => byId.get(h).kind).filter(Boolean))]
    .sort((a, b) => (a === 'discipline' ? -1 : b === 'discipline' ? 1 : a.localeCompare(b)));
  return {
    byId, ids, members, holdersOf, isHolder, leavesOf, ancestors, holders: holderOrder, leaves, flat,
    rank, colors, kinds, worker, topLeaves,
    directHolders: (id) => [...(holdersOf.get(id) || [])].sort((a, b) => holderOrder.indexOf(a) - holderOrder.indexOf(b)),
  };
}

// ------------------------------------------------------------ layout helpers

const subset = (a, b) => { for (const x of a) if (!b.has(x)) return false; return true; };

/** Order signatures so every holder covers a contiguous run. Returns
 *  {order, gaps} where gaps counts holders whose run has holes. */
function orderSignatures(sigs, famHolders, tiebreak) {
  const score = (order) => {
    let gaps = 0;
    for (const h of famHolders) {
      const pos = order.map((s, i) => (s.set.has(h) ? i : -1)).filter((i) => i >= 0);
      if (pos.length) gaps += pos[pos.length - 1] - pos[0] + 1 - pos.length;
    }
    return gaps;
  };
  const tb = (order) => order.reduce((s, sig, i) => s - i * tiebreak(sig), 0);
  if (sigs.length <= 1) return { order: sigs, gaps: 0 };
  let best = null; let bestGaps = Infinity; let bestTb = Infinity;
  if (sigs.length <= 7) {
    const perm = (arr, k = 0) => {
      if (k === arr.length) {
        const g = score(arr);
        const t = tb(arr);
        if (g < bestGaps || (g === bestGaps && t < bestTb - 1e-9)) { best = [...arr]; bestGaps = g; bestTb = t; }
        return;
      }
      for (let i = k; i < arr.length; i++) {
        [arr[k], arr[i]] = [arr[i], arr[k]];
        perm(arr, k + 1);
        [arr[k], arr[i]] = [arr[i], arr[k]];
      }
    };
    perm([...sigs]);
  } else {
    // Greedy insertion: place each signature where it adds the fewest gaps.
    const rest = [...sigs].sort((a, b) => b.set.size - a.set.size);
    best = [rest.shift()];
    for (const s of rest) {
      let at = 0; let g = Infinity;
      for (let i = 0; i <= best.length; i++) {
        const trial = [...best.slice(0, i), s, ...best.slice(i)];
        const sc = score(trial) * 1000 + tb(trial);
        if (sc < g) { g = sc; at = i; }
      }
      best.splice(at, 0, s);
    }
    bestGaps = score(best);
  }
  return { order: best, gaps: bestGaps };
}

/** Split holders into families that can each be drawn along one axis. */
function families(m) {
  const fams = [];
  const byKind = new Map();
  const untyped = [];
  for (const h of m.holders) {
    const k = m.byId.get(h).kind;
    if (!m.leavesOf(h).size) continue;
    if (k) { if (!byKind.has(k)) byKind.set(k, []); byKind.get(k).push(h); } else untyped.push(h);
  }
  for (const [kind, hs] of byKind) fams.push({ kind, holders: hs });
  const sigsFor = (hs) => {
    const map = new Map();
    for (const l of m.leaves) {
      const set = new Set(hs.filter((h) => m.leavesOf(h).has(l)));
      if (!set.size) continue;
      const key = [...set].sort().join('|');
      if (!map.has(key)) map.set(key, { key, set, leaves: [] });
      map.get(key).leaves.push(l);
    }
    return [...map.values()];
  };
  const fits = (hs) => orderSignatures(sigsFor(hs), hs, () => 0).gaps === 0;
  const hull = [];
  for (const fam of fams) {
    while (fam.holders.length > 1 && !fits(fam.holders)) hull.push(fam.holders.pop());
  }
  for (const h of untyped) {
    const home = fams.find((f) => !f.kind && fits([...f.holders, h])) || fams.find((f) => fits([...f.holders, h]));
    if (home) home.holders.push(h); else fams.push({ kind: null, holders: [h] });
  }
  fams.sort((a, b) => (a.kind === 'discipline' ? -1 : b.kind === 'discipline' ? 1 : b.holders.length - a.holders.length));
  const axes = fams.slice(0, 2);
  for (const f of fams.slice(2)) hull.push(...f.holders);
  return { col: axes[0] || { holders: [] }, row: axes[1] || { holders: [] }, hull, sigsFor };
}

/** Depth of each holder inside its family: how many family holders strictly contain it. */
function depths(m, hs) {
  const d = new Map();
  for (const h of hs) {
    const mine = m.leavesOf(h);
    d.set(h, hs.filter((o) => o !== h && mine.size < m.leavesOf(o).size && subset(mine, m.leavesOf(o))).length);
  }
  return d;
}

// ------------------------------------------------------------ sizes

function cardSize(level, id, ctx) {
  if (level === 'overview') return { w: 168, h: 50 };
  if (level === 'expectations') return { w: 196, h: 58 };
  if (level === 'files') {
    const n = ctx.files?.[id]?.length ?? 0;
    return { w: 268, h: 46 + Math.min(n, 9) * 25 + (n > 9 ? 22 : 0) + (n ? 6 : 18) };
  }
  const b = ctx.board.buckets.find((x) => x.id === id);
  const own = ctx.board.expectations.some((e) => e.bucketId === id && !e.fromBucketId);
  return { w: 204, h: 90 + (own ? 18 : 0) + (b ? 0 : 0) };
}

const GAP = {
  overview: { col: 70, row: 40, stack: 14 },
  buckets: { col: 118, row: 56, stack: 20 },
  expectations: { col: 300, row: 70, stack: 34 },
  files: { col: 230, row: 70, stack: 26 },
};

// ------------------------------------------------------------ layouts

/** Overlapping regions: column holders x row holders. */
function layoutOverlap(m, ctx) {
  const { level } = ctx;
  const fam = families(m);
  const gap = GAP[level];
  const hidden = ctx.hiddenHolders || new Set();
  const colH = fam.col.holders; const rowH = fam.row.holders;
  const firstHolder = (s, hs) => Math.min(...[...s.set].map((h) => hs.indexOf(h)));
  const colSigs = orderSignatures(fam.sigsFor(colH), colH, (s) => firstHolder(s, colH) * 10 + s.set.size + avg(s.leaves.map((l) => m.rank.get(l))) * 0.01).order;
  const rowSigs = orderSignatures(fam.sigsFor(rowH), rowH, (s) => firstHolder(s, rowH) * 10 - s.set.size).order;
  const colOf = new Map(); const rowOf = new Map();
  colSigs.forEach((s, i) => s.leaves.forEach((l) => colOf.set(l, i + 1)));
  rowSigs.forEach((s, i) => s.leaves.forEach((l) => rowOf.set(l, i)));
  // Buckets outside every column holder: ones that only deliver go to the
  // left (upstream), the rest to the right (downstream).
  const nCols = colSigs.length + 2;
  const producesOnly = (l) => {
    const ins = ctx.board.expectations.some((e) => e.bucketId === l && e.fromBucketId && e.fromBucketId !== l);
    const outs = ctx.board.expectations.some((e) => e.fromBucketId === l && e.bucketId !== l);
    return outs && !ins;
  };
  for (const l of m.leaves) {
    if (!colOf.has(l)) colOf.set(l, producesOnly(l) ? 0 : nCols - 1);
    if (!rowOf.has(l)) rowOf.set(l, rowSigs.length);
  }
  const nRows = rowSigs.length + 1;

  // Overview hides buckets that sit inside a holder.
  const showLeaf = (l) => level !== 'overview' || !(m.holdersOf.get(l)?.size);
  const size = (l) => (showLeaf(l) ? cardSize(level, l, ctx) : { w: 150, h: 30, ghost: true });
  const cells = new Map();
  for (const l of [...m.leaves].sort((a, b) => m.rank.get(a) - m.rank.get(b) || m.byId.get(a).name.localeCompare(m.byId.get(b).name))) {
    const key = `${colOf.get(l)}:${rowOf.get(l)}`;
    if (!cells.has(key)) cells.set(key, []);
    cells.get(key).push(l);
  }
  const colW = Array(nCols).fill(0); const rowHgt = Array(nRows).fill(0);
  for (const [key, ls] of cells) {
    const [c, r] = key.split(':').map(Number);
    colW[c] = Math.max(colW[c], ...ls.map((l) => size(l).w));
    if ((c === 0 || c === nCols - 1) && r === nRows - 1 && rowH.length) continue; // centred instead
    rowHgt[r] = Math.max(rowHgt[r], ls.reduce((s, l) => s + size(l).h, 0) + gap.stack * (ls.length - 1));
  }

  const colDepth = depths(m, colH); const rowDepth = depths(m, rowH);
  const maxCD = Math.max(0, ...colDepth.values()); const maxRD = Math.max(0, ...rowDepth.values());
  const rowPadTop = (h) => 42 + (maxRD - rowDepth.get(h)) * 30;
  const rowPadX = (h) => 36 + (maxRD - rowDepth.get(h)) * 20;
  const colPadX = (h) => 18 + (maxCD - colDepth.get(h)) * 14;
  const headerH = colH.length ? (level === 'overview' ? 96 : 48) + maxCD * 34 : 0;

  // Column x positions.
  const colX = []; let x = 40 + (rowH.length ? 36 + maxRD * 20 : 0);
  for (let c = 0; c < nCols; c++) {
    colX[c] = x;
    if (colW[c]) x += colW[c] + gap.col; else colX[c] = x - gap.col / 2;
  }
  const width = x + 40;
  const rowY = []; let y = 36 + headerH + (rowH.length ? 42 + maxRD * 30 : 0);
  for (let r = 0; r < nRows; r++) {
    rowY[r] = y;
    if (rowHgt[r]) y += rowHgt[r] + gap.row + (rowH.length ? 30 + maxRD * 12 : 0);
  }
  const height = y + 30;

  const nodes = new Map();
  const gridMid = (rowY[0] + height - 30 - gap.row) / 2;
  for (const [key, ls] of cells) {
    const [c, r] = key.split(':').map(Number);
    const stackH = ls.reduce((s, l) => s + size(l).h, 0) + gap.stack * (ls.length - 1);
    let yy = rowY[r] + (rowHgt[r] - stackH) / 2;
    // Top-level buckets outside every region sit level with the middle of the map.
    if ((c === 0 || c === nCols - 1) && r === nRows - 1 && rowH.length) yy = gridMid - stackH / 2;
    for (const l of ls) {
      const sz = size(l);
      nodes.set(l, { id: l, x: colX[c] + (colW[c] - sz.w) / 2, y: yy, w: sz.w, h: sz.h, ghost: !!sz.ghost, type: 'card' });
      yy += sz.h + gap.stack;
    }
  }

  const visibleHolder = (h) => !hidden.has(h) && (level !== 'overview' || !(m.holdersOf.get(h)?.size));
  const bands = [];
  const leafRect = (ls) => {
    const ns = [...ls].map((l) => nodes.get(l)).filter(Boolean);
    return { x0: Math.min(...ns.map((n) => n.x)), y0: Math.min(...ns.map((n) => n.y)), x1: Math.max(...ns.map((n) => n.x + n.w)), y1: Math.max(...ns.map((n) => n.y + n.h)) };
  };
  for (const h of colH) {
    const r = leafRect(m.leavesOf(h));
    const px = colPadX(h);
    const top = 30 + (colDepth.get(h)) * 34;
    bands.push({ id: h, family: 'col', x: r.x0 - px, y: top, w: r.x1 - r.x0 + px * 2, h: r.y1 - top + 26 + (maxCD - colDepth.get(h)) * 12, depth: colDepth.get(h), show: visibleHolder(h) });
  }
  for (const h of rowH) {
    const r = leafRect(m.leavesOf(h));
    const px = rowPadX(h);
    bands.push({ id: h, family: 'row', x: r.x0 - px, y: r.y0 - rowPadTop(h), w: r.x1 - r.x0 + px * 2, h: r.y1 - r.y0 + rowPadTop(h) + 18 + (maxRD - rowDepth.get(h)) * 12, depth: rowDepth.get(h), show: visibleHolder(h) });
  }
  for (const h of fam.hull) {
    const r = leafRect(m.leavesOf(h));
    bands.push({ id: h, family: 'hull', x: r.x0 - 12, y: r.y0 - 34, w: r.x1 - r.x0 + 24, h: r.y1 - r.y0 + 46, depth: 0, show: visibleHolder(h) });
  }
  // Holder labels are nodes too, so arrows can start or end at a holder.
  for (const b of bands) {
    if (!b.show) continue;
    const big = level === 'overview';
    const lw = big ? 196 : labelWidth(m.byId.get(b.id).name);
    nodes.set(b.id, { id: b.id, type: big ? 'holder-card' : 'holder', x: b.x + 12, y: b.y + 10, w: lw, h: big ? 62 : 26 });
  }
  return { nodes, bands, width, height, columns: [] };
}

const avg = (xs) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0);
const labelWidth = (name) => Math.min(260, 92 + name.length * 7.2);

/** No bucket holds another: columns by flow. */
function layoutFlat(m, ctx) {
  const { level } = ctx;
  const gap = GAP[level];
  const byRank = new Map();
  for (const id of m.ids) {
    const r = m.rank.get(id);
    if (!byRank.has(r)) byRank.set(r, []);
    byRank.get(r).push(id);
  }
  const ranks = [...byRank.keys()].sort((a, b) => a - b);
  // Order each column by where its producers sit (barycentre), to cut crossings.
  const pos = new Map();
  const preds = (id) => ctx.board.expectations.filter((e) => e.bucketId === id && e.fromBucketId && e.fromBucketId !== id).map((e) => e.fromBucketId);
  const nodes = new Map(); const columns = [];
  let x = 60;
  ranks.forEach((r, ci) => {
    const col = byRank.get(r);
    col.sort((a, b) => {
      const pa = preds(a).map((p) => pos.get(p)).filter((v) => v != null);
      const pb = preds(b).map((p) => pos.get(p)).filter((v) => v != null);
      return (pa.length ? avg(pa) : 1e6) - (pb.length ? avg(pb) : 1e6) || m.ids.indexOf(a) - m.ids.indexOf(b);
    });
    let y = 110; let w = 0;
    col.forEach((id, i) => {
      const sz = cardSize(level, id, ctx);
      nodes.set(id, { id, x, y, w: sz.w, h: sz.h, type: 'card' });
      pos.set(id, i);
      y += sz.h + gap.stack + 24;
      w = Math.max(w, sz.w);
    });
    const label = ci === 0 ? 'Upstream' : ci === ranks.length - 1 ? 'Downstream' : `Step ${ci + 1}`;
    columns.push({ x, label });
    x += w + gap.col + 30;
  });
  const height = Math.max(...[...nodes.values()].map((n) => n.y + n.h), 300) + 60;
  return { nodes, bands: [], width: x + 40, height, columns };
}

/** Group by one kind of holder: lanes, one per holder of that kind. */
function layoutLens(m, ctx) {
  const { level, lens } = ctx;
  const gap = GAP[level];
  const lanesH = m.holders.filter((h) => m.byId.get(h).kind === lens && ![...m.ancestors(h)].some((a) => m.byId.get(a).kind === lens))
    .sort((a, b) => m.rank.get(a) - m.rank.get(b));
  const laneOf = new Map();
  for (const l of m.leaves) {
    const home = lanesH.find((h) => m.leavesOf(h).has(l));
    laneOf.set(l, home ?? null);
  }
  // Holders of other kinds that expectations point at get a card in the rest lane.
  const endpoints = new Set(ctx.board.expectations.flatMap((e) => [e.bucketId, e.fromBucketId]).filter(Boolean));
  const extra = m.holders.filter((h) => endpoints.has(h) && !lanesH.includes(h) && m.byId.get(h).kind !== lens);
  for (const h of extra) laneOf.set(h, null);
  const lanes = [...lanesH.map((h) => ({ id: h })), { id: null }];
  const nodes = new Map(); const bands = [];
  let x = 40;
  for (const lane of lanes) {
    const items = [...laneOf.entries()].filter(([, v]) => v === lane.id).map(([k]) => k)
      .sort((a, b) => m.rank.get(a) - m.rank.get(b) || m.byId.get(a).name.localeCompare(m.byId.get(b).name));
    if (lane.id === null && !items.length) continue;
    let y = 100; let w = 260;
    const collapsed = level === 'overview';
    // Holders of the same kind inside the lane (Island Market inside Act 1)
    // become sub-groups, so nesting stays visible.
    const subs = lane.id ? [...(m.members.get(lane.id) || [])].filter((h) => m.isHolder(h) && m.byId.get(h).kind === lens) : [];
    const subOf = new Map(items.map((id) => [id, subs.find((h) => m.leavesOf(h).has(id)) ?? null]));
    const groups = [...subs.map((h) => ({ h, ids: items.filter((id) => subOf.get(id) === h) })), { h: null, ids: items.filter((id) => subOf.get(id) === null) }];
    for (const g of groups) {
      if (!g.ids.length) continue;
      if (g.h && !collapsed) {
        nodes.set(g.h, { id: g.h, type: 'sub-head', x: x + 18, y, w: 236, h: 24 });
        y += 32;
      }
      for (const id of g.ids) {
        const sz = collapsed ? { w: 236, h: 0 } : laneCardSize(level, id, ctx);
        if (!collapsed) nodes.set(id, { id, x: x + 22, y, w: sz.w, h: sz.h, type: 'card', lane: true, under: g.h || lane.id });
        w = Math.max(w, sz.w + 44);
        y += collapsed ? 0 : sz.h + gap.stack;
      }
      if (g.h && !collapsed) y += 8;
    }
    const laneH = collapsed ? 110 : Math.max(y - 40, 220);
    bands.push({ id: lane.id, family: 'lane', x, y: 40, w, h: laneH, items, show: true });
    if (lane.id) nodes.set(lane.id, { id: lane.id, type: collapsed ? 'holder-card' : 'lane-head', x: x + 12, y: 50, w: w - 24, h: collapsed ? 62 : 34 });
    x += w + (level === 'expectations' ? 300 : 200);
  }
  const height = Math.max(...bands.map((b) => b.y + b.h), 300) + 50;
  return { nodes, bands, width: x, height, columns: [] };
}

function laneCardSize(level, id, ctx) {
  if (level === 'files') return cardSize('files', id, ctx);
  if (level === 'expectations') return { w: 236, h: 58 };
  return { w: 236, h: 62 };
}

// ------------------------------------------------------------ arrows

function bezier(a, b) {
  const dx = Math.max(50, Math.abs(b.x - a.x) * 0.45);
  const c1 = { x: a.x + dx * a.dir, y: a.y };
  const c2 = { x: b.x + dx * b.dir, y: b.y };
  return { d: `M${a.x},${a.y} C${c1.x},${c1.y} ${c2.x},${c2.y} ${b.x},${b.y}`, c1, c2 };
}
const at = (a, c1, c2, b, t) => {
  const u = 1 - t;
  return {
    x: u * u * u * a.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t * t * t * b.x,
    y: u * u * u * a.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t * t * t * b.y,
  };
};

/** Which visible node(s) stand for a bucket at this zoom level. */
function reps(m, layout, id) {
  if (layout.nodes.has(id) && !layout.nodes.get(id).ghost) return [id];
  const anc = [...m.ancestors(id)].filter((h) => layout.nodes.has(h));
  const top = anc.filter((h) => ![...m.ancestors(h)].some((a) => layout.nodes.has(a)));
  return top;
}

function fileRowY(node, path, ctx) {
  const list = ctx.files?.[node.id] || [];
  const i = list.findIndex((f) => f.path === path);
  if (i < 0 || i >= 9) return null;
  return node.y + 44 + i * 25 + 12;
}

export function routeArrows(m, layout, ctx, expectations) {
  const agg = ctx.level === 'overview';
  const raw = [];
  for (const e of expectations) {
    const from = e.fromBucketId || e.bucketId;
    if (from === e.bucketId) continue; // own goals show on the card
    const ss = reps(m, layout, from); const ts = reps(m, layout, e.bucketId);
    for (const s of ss) for (const t of ts) if (s !== t) raw.push({ e, s, t });
  }
  let arrows;
  if (agg) {
    const map = new Map();
    for (const r of raw) {
      const k = `${r.s}>${r.t}`;
      if (!map.has(k)) map.set(k, { s: r.s, t: r.t, list: [] });
      if (!map.get(k).list.includes(r.e)) map.get(k).list.push(r.e);
    }
    arrows = [...map.values()].map((a) => {
      const states = a.list.map(stateOf);
      const open = states.filter((s) => s !== 'met').length;
      const blocked = states.filter((s) => s === 'blocked').length;
      const st = blocked ? 'blocked' : states.includes('pending') ? 'pending' : states.includes('working') ? 'working' : states.includes('delivered') ? 'delivered' : 'met';
      return { ...a, state: st, count: a.list.length, label: open ? `${open} open${blocked ? ` · ${blocked} blocked` : ''}` : `${a.list.length} met`, key: `${a.s}>${a.t}` };
    });
  } else {
    arrows = raw.map((r) => ({ s: r.s, t: r.t, list: [r.e], e: r.e, state: stateOf(r.e), count: 1, key: `${r.e.id}:${r.s}>${r.t}` }));
  }
  // Ports: spread arrows along each side of a node, ordered by the other end.
  const sides = new Map();
  const portKey = (id, side) => `${id}|${side}`;
  for (const a of arrows) {
    const S = layout.nodes.get(a.s); const T = layout.nodes.get(a.t);
    const forward = S.x + S.w / 2 <= T.x + T.w / 2;
    a.sSide = forward ? 'r' : 'l'; a.tSide = forward ? 'l' : 'r';
    for (const [id, side, other] of [[a.s, a.sSide, T], [a.t, a.tSide, S]]) {
      const k = portKey(id, side);
      if (!sides.has(k)) sides.set(k, []);
      sides.get(k).push({ a, oy: other.y + other.h / 2 });
    }
  }
  for (const [k, list] of sides) {
    const [id, side] = k.split('|');
    const n = layout.nodes.get(id);
    list.sort((p, q) => p.oy - q.oy);
    const top = n.type === 'holder' ? n.y + n.h / 2 : n.y + Math.min(26, n.h / 3);
    const bottom = n.type === 'holder' ? n.y + n.h / 2 : n.y + n.h - 12;
    list.forEach((p, i) => {
      let yy = list.length === 1 ? (n.type === 'card' ? n.y + Math.min(n.h / 2, 44) : n.y + n.h / 2) : top + ((bottom - top) * i) / (list.length - 1);
      // At the Files level an arrow starts at the file that delivers it.
      if (ctx.level === 'files' && p.a.e && p.a.s === id && side === p.a.sSide && n.type === 'card') {
        const f = p.a.e.deliveredFiles?.[0];
        const fy = f ? fileRowY(n, f, ctx) : null;
        if (fy) yy = fy;
      }
      const pt = { x: side === 'r' ? n.x + n.w : n.x, y: yy, dir: side === 'r' ? 1 : -1 };
      if (p.a.s === id && side === p.a.sSide) p.a.p0 = pt; else p.a.p1 = pt;
    });
  }
  for (const a of arrows) {
    const { d, c1, c2 } = bezier(a.p0, a.p1);
    a.d = d;
    a.mid = at(a.p0, c1, c2, a.p1, 0.5);
    a.curve = [a.p0, c1, c2, a.p1];
  }
  return arrows;
}

/** Put labels where they do not cover cards or each other. */
function placeLabels(arrows, layout, sizeOf) {
  const boxes = [...layout.nodes.values()].filter((n) => !n.ghost).map((n) => ({ x: n.x - 6, y: n.y - 6, w: n.w + 12, h: n.h + 12 }));
  const hit = (b) => boxes.some((o) => b.x < o.x + o.w && b.x + b.w > o.x && b.y < o.y + o.h && b.y + b.h > o.y);
  for (const a of arrows) {
    const { w, h } = sizeOf(a);
    let best = null;
    for (const t of [0.5, 0.42, 0.58, 0.34, 0.66, 0.27, 0.73, 0.2, 0.8]) {
      const p = at(...a.curve, t);
      for (const dy of [0, -h - 4, h + 4]) {
        const b = { x: p.x - w / 2, y: p.y - h / 2 + dy, w, h };
        if (!hit(b)) { best = b; break; }
      }
      if (best) break;
    }
    if (!best) {
      const p = a.mid; best = { x: p.x - w / 2, y: p.y - h / 2, w, h };
      for (let i = 1; i < 12 && hit(best); i++) best.y += (i % 2 ? 1 : -1) * i * (h + 4);
    }
    best.x = Math.max(8, best.x); best.y = Math.max(8, best.y);
    a.box = best;
    boxes.push({ x: best.x - 3, y: best.y - 3, w: best.w + 6, h: best.h + 6 });
  }
}

// ------------------------------------------------------------ render

const pillW = (text) => Math.min(330, 48 + text.length * 6.4);

export function mapHTML(m, ctx) {
  const { board, level, lens } = ctx;
  if (!board.buckets.length) {
    return `<div class="empty">${icon('bucket')}<div class="big">No buckets in this repository</div><div>Create one with <span class="mono">buckets create &lt;name&gt;</span>.</div></div>`;
  }
  const layout = lens ? layoutLens(m, ctx) : m.flat ? layoutFlat(m, ctx) : layoutOverlap(m, ctx);
  const visible = ctx.expectations;
  const arrows = routeArrows(m, layout, ctx, visible);
  const sel = ctx.selected;
  const related = new Set();
  if (sel) {
    related.add(sel);
    for (const a of arrows) if (a.s === sel || a.t === sel || a.list.some((e) => e.bucketId === sel || e.fromBucketId === sel)) { related.add(a.s); related.add(a.t); }
    for (const h of m.ancestors(sel)) related.add(h);
  }
  const focus = sel && level === 'expectations';
  const labelSize = (a) => {
    if (level === 'expectations' && a.e) return { w: 236, h: 66 };
    return { w: pillW(arrowText(a)), h: 22 };
  };
  placeLabels(arrows, layout, labelSize);
  if (lens) {
    for (const b of layout.bands) if (b.family === 'lane' && !b.id) b.title = `No ${lens}`;
  }

  const W = Math.max(layout.width, ...arrows.map((a) => a.box.x + a.box.w + 30));
  // Room below for the legend that floats over the bottom of the canvas.
  const H = Math.max(layout.height, ...arrows.map((a) => a.box.y + a.box.h + 30)) + 60;

  // Regions.
  const bandHTML = layout.bands.filter((b) => b.show !== false).map((b) => {
    if (b.family === 'lane') {
      const c = b.id ? m.colors[b.id] : 'var(--faint)';
      const head = b.id ? '' : `<div class="lane-head rest" style="left:${b.x + 12}px;top:50px;width:${b.w - 24}px"><span class="dot" style="--c:var(--faint)"></span><b>${esc(b.title || 'Other buckets')}</b><span class="faint">${b.items.length} bucket${b.items.length === 1 ? '' : 's'}</span></div>`;
      return `<div class="lane ${b.id ? '' : 'rest'}" style="left:${b.x}px;top:${b.y}px;width:${b.w}px;height:${b.h}px;--c:${c}"></div>${head}`;
    }
    const c = m.colors[b.id];
    const on = sel && m.ancestors(sel).has(b.id);
    return `<div class="region ${b.family} ${on ? 'on' : ''} ${focus && !related.has(b.id) ? 'faded' : ''}" data-act="map-select" data-id="${b.id}" style="left:${b.x}px;top:${b.y}px;width:${b.w}px;height:${b.h}px;--c:${c}"></div>`;
  }).join('');
  const colHeads = layout.columns.map((c) => `<div class="col-head" style="left:${c.x}px;top:56px">${esc(c.label)}</div>`).join('');

  // Arrows.
  const svgArrows = arrows.map((a) => {
    const st = STATE[a.state];
    const hot = sel && (a.s === sel || a.t === sel);
    const dim = sel && !hot && (focus || level === 'files');
    const wdt = level === 'overview' ? 1.4 + Math.min(a.count, 6) * 0.55 : a.state === 'delivered' ? 2.6 : a.state === 'met' ? 1.4 : 1.8;
    return `<path d="${a.d}" class="arrow ${a.state} ${hot ? 'hot' : ''} ${dim ? 'dim' : ''}" stroke="${st.color}" stroke-width="${hot ? wdt + 0.8 : wdt}" ${st.dash ? `stroke-dasharray="${st.dash}"` : ''} marker-end="url(#mk-${a.state})"/>
      <circle cx="${a.p0.x}" cy="${a.p0.y}" r="3.2" class="port" stroke="${st.color}"/>`;
  }).join('');
  const markers = Object.entries(STATE).map(([k, s]) => `<marker id="mk-${k}" viewBox="0 0 10 10" refX="8.5" refY="5" markerUnits="userSpaceOnUse" markerWidth="11" markerHeight="11" orient="auto-start-reverse"><path d="M1,1 L9,5 L1,9" fill="none" stroke="${s.color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></marker>`).join('');

  const labels = arrows.filter(() => !(lens && level !== 'expectations' && level !== 'overview')).map((a) => {
    const dim = sel && !(a.s === sel || a.t === sel) && (focus || level === 'files');
    const st = STATE[a.state];
    const style = `left:${a.box.x}px;top:${a.box.y}px;width:${a.box.w}px;--c:${st.color}`;
    if (level === 'expectations' && a.e) return expCard(a.e, m, style, dim, ctx);
    const ids = a.list.map((e) => e.id).join(',');
    return `<button class="arrow-label ${a.state} ${dim ? 'dim' : ''}" style="${style}" data-act="map-exp" data-ids="${ids}" title="${esc(a.list.map((e) => e.description).join('\n'))}">${icon(st.icon, 'sm')}<span class="ellipsis">${esc(arrowText(a))}</span></button>`;
  }).join('');

  const cards = [...layout.nodes.values()].map((n) => {
    if (n.ghost) return '';
    const dim = focus && !related.has(n.id);
    if (n.type === 'holder') return holderPill(n, m, ctx, dim);
    if (n.type === 'holder-card' || n.type === 'lane-head') return holderCard(n, m, ctx, dim);
    if (n.type === 'sub-head') return `<button class="sub-head" style="left:${n.x}px;top:${n.y}px;width:${n.w}px;--c:${m.colors[n.id]}" data-act="map-select" data-id="${n.id}"><span class="sq" style="--c:${m.colors[n.id]}"></span><b>${esc(m.byId.get(n.id).name)}</b><span class="faint">${m.leavesOf(n.id).size} buckets</span></button>`;
    return bucketCard(n, m, ctx, dim);
  }).join('');

  return `<div class="map-world" style="width:${W}px;height:${H}px">
    ${bandHTML}${colHeads}
    <svg class="map-svg" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}"><defs>${markers}</defs>${svgArrows}</svg>
    ${cards}${labels}
  </div>`;
}

function arrowText(a) {
  if (a.e) return `${shortText(a.e.description, 34)} · ${a.e.status === 'delivered' ? 'Delivered, check it' : STATE[a.state].long}`;
  return a.label;
}
const shortText = (s, n) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);

function memberDots(id, m) {
  return m.directHolders(id).map((h) => `<span class="mdot" style="--c:${m.colors[h]}" title="${esc(m.byId.get(h).name)}"></span>`).join('');
}

function progress(id, ctx) {
  const waits = ctx.board.expectations.filter((e) => e.bucketId === id);
  if (!waits.length) return '';
  const met = waits.filter((e) => stateOf(e) === 'met' || stateOf(e) === 'delivered').length;
  const blocked = waits.some((e) => stateOf(e) === 'blocked');
  return `<span class="ratio ${met === waits.length ? 'done' : blocked ? 'blocked' : ''}" title="${met} of ${waits.length} expectations delivered">${met}/${waits.length}</span>`;
}

function bucketCard(n, m, ctx, dim) {
  const b = m.byId.get(n.id);
  const { level } = ctx;
  const c = m.colors[n.id];
  const sel = ctx.selected === n.id;
  const style = `left:${n.x}px;top:${n.y}px;width:${n.w}px;height:${n.h}px;--c:${c}`;
  const changes = b.changes.added + b.changes.modified + b.changes.deleted;
  const locks = ctx.board.locks.filter((l) => l.bucketId === n.id);
  const direct = m.directHolders(n.id);
  const where = m.flat ? `<span class="mono">${esc(ctx.repoName)}/${esc(b.path)}</span>`
    : direct.length ? `${memberDots(n.id, m)}<span>in ${direct.length} bucket${direct.length === 1 ? '' : 's'}</span>` : '<span>top level</span>';
  const isHolder = m.isHolder(n.id);
  const head = `<div class="card-head"><span class="dot" style="--c:${c}"></span><span class="name ellipsis">${esc(b.name)}</span>${isHolder ? `<span class="pill plain" title="Holds ${m.members.get(n.id).size} buckets">${icon('bucket', 'sm')}${m.members.get(n.id).size}</span>` : ''}${progress(n.id, ctx)}</div>`;
  if (level === 'overview') {
    return `<div class="map-card compact ${sel ? 'sel' : ''} ${dim ? 'dim' : ''}" style="${style}" data-act="map-select" data-id="${n.id}">${head}<div class="card-sub">${where}</div></div>`;
  }
  if (level === 'expectations' || (n.lane && level !== 'files')) {
    const also = n.lane ? alsoIn(n.id, m, n.under) : '';
    return `<div class="map-card compact ${sel ? 'sel' : ''} ${dim ? 'dim' : ''}" style="${style}" data-act="map-select" data-id="${n.id}">${head}<div class="card-sub">${n.lane ? also || '<span>no other buckets</span>' : where}</div></div>`;
  }
  const pills = [];
  if (ctx.show.uncommitted) pills.push(changes ? `<span class="pill modified">${changes} uncommitted</span>` : '<span class="pill plain">Clean</span>');
  if (ctx.show.locks && locks.length) pills.push(`<span class="pill lock">${icon('lock', 'sm')}${locks.length}</span>`);
  if (level !== 'files') pills.push(`<span class="pill plain">${b.fileCount} file${b.fileCount === 1 ? '' : 's'}</span>`);
  const own = ctx.board.expectations.filter((e) => e.bucketId === n.id && !e.fromBucketId);
  const ownLine = own.length ? `<div class="own" title="${esc(own.map((e) => e.description).join('\n'))}">${icon('flag', 'sm')}<span class="ellipsis">own goal: ${esc(own[0].description)}</span></div>` : '';
  let files = '';
  if (level === 'files') {
    const list = ctx.files?.[n.id];
    if (!list) files = '<div class="files-loading"><div class="spinner"></div></div>';
    else {
      const delivering = new Set(ctx.board.expectations.filter((e) => (e.fromBucketId || e.bucketId) === n.id).flatMap((e) => e.deliveredFiles || []));
      files = `<div class="card-files">${list.slice(0, 9).map((f) => {
        const [, name] = splitPath(f.path);
        const st = f.status === 'committed' ? (delivering.has(f.path) ? 'delivered' : 'committed') : f.status;
        return `<div class="cf ${delivering.has(f.path) ? 'out' : ''}" data-act="map-file" data-id="${n.id}" data-path="${esc(f.path)}" title="${esc(f.path)}">
          <span class="sw" style="--k:${kindColor(f.path)}">${thumb(n.id, f, ctx)}</span>
          <span class="ellipsis grow">${esc(name)}</span>
          ${f.lock && ctx.show.locks ? `<span class="lk" title="Locked by ${esc(f.lock.owner)}">${icon('lock', 'sm')}</span>` : ''}
          <span class="fs ${st}">${{ committed: '', delivered: 'delivered', new: 'new', modified: 'modified', deleted: 'deleted' }[st] || ''}</span></div>`;
      }).join('')}${list.length > 9 ? `<div class="cf more">+${list.length - 9} more</div>` : ''}${list.length ? '' : '<div class="cf more">No files yet</div>'}</div>`;
    }
  }
  return `<div class="map-card ${sel ? 'sel' : ''} ${dim ? 'dim' : ''} ${level}" style="${style}" data-act="map-select" data-id="${n.id}">
    ${head}<div class="card-sub">${where}</div>
    ${level === 'files' ? files : `<div class="card-pills">${pills.join('')}</div>${ownLine}`}
  </div>`;
}

function thumb(bucketId, f, ctx) {
  const url = ctx.thumbs?.get(`${bucketId}|${f.path}|${f.hash || f.committedHash}`);
  return url ? `<img src="${url}" alt="">` : '';
}

function alsoIn(id, m, under) {
  const skip = new Set(under ? [under, ...m.ancestors(under)] : []);
  const others = m.directHolders(id).filter((h) => !skip.has(h));
  if (!others.length) return '';
  return `<span class="faint">also in</span>${others.map((h) => `<span class="tagc" style="--c:${m.colors[h]}">${esc(m.byId.get(h).name)}</span>`).join('')}`;
}

function holderPill(n, m, ctx, dim) {
  const b = m.byId.get(n.id);
  const count = m.members.get(n.id)?.size ?? 0;
  const sel = ctx.selected === n.id;
  return `<button class="holder-pill ${sel ? 'sel' : ''} ${dim ? 'dim' : ''}" style="left:${n.x}px;top:${n.y}px;--c:${m.colors[n.id]}" data-act="map-select" data-id="${n.id}" title="${esc(b.name)}${b.kind ? ` (${esc(b.kind)})` : ''}">
    <span class="dot" style="--c:${m.colors[n.id]}"></span><b>${esc(b.name)}</b><span class="faint">${count} bucket${count === 1 ? '' : 's'}</span></button>`;
}

/** Summary of a holder: its buckets, how much of what is expected of them is delivered. */
export function holderStats(id, m, board) {
  const inside = m.leavesOf(id);
  const exps = board.expectations.filter((e) => inside.has(e.fromBucketId || e.bucketId));
  const done = exps.filter((e) => ['delivered', 'met'].includes(stateOf(e))).length;
  const blocked = exps.filter((e) => stateOf(e) === 'blocked').length;
  const uncommitted = [...inside].reduce((s, l) => { const b = m.byId.get(l); return s + (b ? b.changes.added + b.changes.modified + b.changes.deleted : 0); }, 0);
  const locks = board.locks.filter((l) => inside.has(l.bucketId)).length;
  return { n: inside.size, total: exps.length, done, blocked, uncommitted, locks };
}

function holderCard(n, m, ctx, dim) {
  const b = m.byId.get(n.id);
  const s = holderStats(n.id, m, ctx.board);
  const sel = ctx.selected === n.id;
  const pct = s.total ? Math.round((s.done / s.total) * 100) : 0;
  const bits = [`${s.n} bucket${s.n === 1 ? '' : 's'}`];
  if (s.uncommitted) bits.push(`${s.uncommitted} uncommitted`);
  if (s.locks) bits.push(`${s.locks} lock${s.locks === 1 ? '' : 's'}`);
  if (s.blocked) bits.push(`${s.blocked} blocked`);
  if (n.type === 'lane-head') {
    return `<div class="lane-head ${sel ? 'sel' : ''}" style="left:${n.x}px;top:${n.y}px;width:${n.w}px;--c:${m.colors[n.id]}" data-act="map-select" data-id="${n.id}">
      <span class="dot" style="--c:${m.colors[n.id]}"></span><b class="ellipsis">${esc(b.name)}</b><span class="faint">${s.n} buckets · ${s.done}/${s.total} delivered</span></div>`;
  }
  return `<div class="holder-card ${sel ? 'sel' : ''} ${dim ? 'dim' : ''}" style="left:${n.x}px;top:${n.y}px;width:${n.w}px;--c:${m.colors[n.id]}" data-act="map-select" data-id="${n.id}">
    <div class="card-head"><span class="dot" style="--c:${m.colors[n.id]}"></span><span class="name ellipsis">${esc(b.name)}</span></div>
    <div class="card-sub"><span class="ellipsis">${bits.join(' · ')}</span></div>
    <div class="bar"><span style="width:${pct}%"></span><em>${s.done}/${s.total}</em></div>
  </div>`;
}

export function stepDots(e) {
  const i = stepIndex(e);
  const st = stateOf(e);
  return `<span class="steps ${st}">${[0, 1, 2, 3].map((k) => `<i class="${k < i ? 'done' : k === i ? 'now' : ''}"></i>`).join('<b></b>')}</span>`;
}

function expCard(e, m, style, dim, ctx) {
  const st = stateOf(e);
  const by = e.createdBy ? `asked by ${esc(e.createdBy.split('@')[0])}` : 'asked';
  const files = e.deliveredFiles?.length ? ` · ${e.deliveredFiles.length} file${e.deliveredFiles.length === 1 ? '' : 's'}` : '';
  return `<button class="exp-card ${st} ${dim ? 'dim' : ''} ${ctx.selectedExp === e.id ? 'sel' : ''}" style="${style}" data-act="map-exp" data-ids="${e.id}">
    <div class="t ellipsis">${esc(e.description)}</div>
    <div class="row">${stepDots(e)}<span class="st">${STATE[st].long}</span></div>
    <div class="m ellipsis">${by} · ${ago(e.createdAt)}${files}${e.note && st === 'blocked' ? ` · ${esc(e.note)}` : ''}</div>
  </button>`;
}

// ------------------------------------------------------------ zoom slider

export function zoomSlider(level) {
  const idx = LEVELS.indexOf(level);
  const stops = [...LEVELS].reverse().map((l) => {
    const i = LEVELS.indexOf(l);
    return `<button class="stop ${i === idx ? 'on' : ''} ${i < idx ? 'below' : ''}" data-act="map-level" data-level="${l}" title="${LEVEL_HINT[l]}"><i></i><span>${LEVEL_LABEL[l]}<em>${LEVEL_HINT[l]}</em></span></button>`;
  }).join('');
  return `<div class="zoom">
    <button class="zbtn" data-act="map-zoom" data-d="1" title="More detail (Ctrl +)">${icon('plus', 'sm')}</button>
    <div class="track" style="--p:${idx / (LEVELS.length - 1)}">${stops}</div>
    <button class="zbtn" data-act="map-zoom" data-d="-1" title="Less detail (Ctrl −)"><svg class="i sm" viewBox="0 0 24 24"><path d="M5 12h14"/></svg></button>
    <div class="kbd">Ctrl + / −</div>
  </div>`;
}

export function legend() {
  const row = (k, text) => `<div><svg width="22" height="6"><line x1="0" y1="3" x2="22" y2="3" stroke="${STATE[k].color}" stroke-width="2" ${STATE[k].dash ? `stroke-dasharray="${STATE[k].dash === '6 5' ? '4 3' : '3 3'}"` : ''}/></svg>${text}</div>`;
  return `<div class="legend">${row('pending', 'Pending')}${row('working', 'In progress')}${row('delivered', 'Delivered, waiting for you')}${row('met', 'Met')}${row('blocked', 'Blocked')}</div>`;
}
