// A built-in benchmark for the map, run inside the real web view with
// BUCKETS_OPEN="view=map,level=groups,bench=1". Prints frame times for
// dragging and Ctrl+wheel zooming, and how long each level takes to draw.
import { api } from './api.js';

const frames = (n, step) => new Promise((resolve) => {
  const times = []; let last = performance.now(); let i = 0;
  const tick = (t) => {
    times.push(t - last); last = t;
    step(i++);
    if (i < n) requestAnimationFrame(tick); else resolve(times.slice(2));
  };
  requestAnimationFrame(tick);
});
const stats = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const avg = xs.reduce((a, b) => a + b, 0) / xs.length;
  return `avg ${avg.toFixed(1)} ms, p95 ${s[Math.floor(s.length * 0.95)].toFixed(1)} ms, max ${s[s.length - 1].toFixed(1)} ms, ${(1000 / avg).toFixed(0)} fps`;
};
const log = (line) => api.perf(line).catch(() => {});

export async function runBench({ setLevel, levels, startedAt }) {
  await log(`first map drawn ${(performance.now() - startedAt).toFixed(0)} ms after start`);
  for (const level of levels) {
    const t = performance.now();
    await setLevel(level);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    await log(`level ${level}: drawn in ${(performance.now() - t).toFixed(0)} ms`);
  }
  await setLevel('groups');
  await new Promise((r) => setTimeout(r, 500));
  const canvas = document.getElementById('map-canvas');
  if (!canvas) return;
  // Drag: move the view by a few pixels each frame, like a mouse drag.
  const down = new MouseEvent('mousedown', { button: 0, clientX: 800, clientY: 600, bubbles: true });
  canvas.dispatchEvent(down);
  const drag = await frames(120, (i) => window.dispatchEvent(new MouseEvent('mousemove', { clientX: 800 - Math.sin(i / 12) * 300, clientY: 600 - Math.cos(i / 15) * 200, bubbles: true })));
  window.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
  await log(`drag: ${stats(drag)}`);
  // Ctrl+wheel: a smooth zoom in and back out, staying within one level.
  const r = canvas.getBoundingClientRect();
  const zoom = await frames(120, (i) => canvas.dispatchEvent(new WheelEvent('wheel', {
    deltaY: i < 60 ? -6 : 6, ctrlKey: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2, bubbles: true, cancelable: true,
  })));
  await log(`wheel zoom: ${stats(zoom)}`);
  // Plain wheel: scrolling the canvas.
  const scroll = await frames(120, (i) => canvas.dispatchEvent(new WheelEvent('wheel', { deltaY: i < 60 ? 30 : -30, bubbles: true, cancelable: true })) || (canvas.scrollTop += i < 60 ? 6 : -6));
  await log(`wheel scroll: ${stats(scroll)}`);
  // Raw repaint cost: nudge the drawing by one pixel each frame.
  const world = canvas.querySelector('.map-world');
  const base = world.style.transform;
  const nudge = await frames(90, (i) => { world.style.transform = `${base} translate(${i % 2}px, 0)`; });
  world.style.transform = base;
  await log(`repaint whole map: ${stats(nudge)}`);
  const bg = await frames(90, (i) => { document.body.style.background = i % 2 ? '#101114' : '#0f1114'; });
  document.body.style.background = '';
  await log(`repaint whole window: ${stats(bg)}`);
  await log('done');
}
