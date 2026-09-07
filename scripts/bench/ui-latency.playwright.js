async (page) => {
  const BASE = 'http://localhost:4173/index.browser.html';
  const RUNS = 3;
  // light = the mock's showcase turn; stress = 100 markdown-heavy pairs seeded
  // and a 300-token streamed answer (see src/lib/stress.mock.ts).
  const SCENARIOS = { light: '', stress: '?stress=100&tokens=300&cadence=16' };
  const median = (a) => { const s = [...a].sort((x, y) => x - y); return s[Math.floor(s.length / 2)]; };
  const results = {};
  const add = (k, v) => (results[k] ??= []).push(v);

  const install = () => page.evaluate(() => {
    window.__perf = { longtasks: [], events: [] };
    new PerformanceObserver((l) => { for (const e of l.getEntries()) window.__perf.longtasks.push({ start: Math.round(e.startTime), dur: Math.round(e.duration) }); }).observe({ type: 'longtask', buffered: true });
    new PerformanceObserver((l) => { for (const e of l.getEntries()) { if (['click','keydown','pointerdown'].includes(e.name)) window.__perf.events.push({ name: e.name, start: Math.round(e.startTime), dur: e.duration, proc: Math.round(e.processingEnd - e.processingStart) }); } }).observe({ type: 'event', buffered: true, durationThreshold: 16 });
  });
  const mark = () => page.evaluate(() => { window.__perf.longtasks.length = 0; window.__perf.events.length = 0; });
  // First frame after the interaction: rAF-based "time to visible change" using MutationObserver.
  const armMutation = () => page.evaluate(() => {
    window.__mut = { t0: performance.now(), first: null };
    const mo = new MutationObserver(() => { if (window.__mut.first == null) { window.__mut.first = performance.now(); mo.disconnect(); } });
    mo.observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
  });
  const readMutation = () => page.evaluate(() => window.__mut.first == null ? null : Math.round(window.__mut.first - window.__mut.t0));
  const grab = async (label) => {
    const p = await page.evaluate(() => window.__perf);
    add(label + ':longtask_n', p.longtasks.length);
    const lt = p.longtasks.reduce((a, e) => a + e.dur, 0);
    add(label + ':longtask_ms', lt);
    add(label + ':longtask_max', Math.max(0, ...p.longtasks.map((e) => e.dur)));
    const inp = Math.max(0, ...p.events.map((e) => e.dur));
    add(label + ':inp_ms', inp);
    await mark();
  };

  const all = {};
  for (const [scenario, query] of Object.entries(SCENARIOS)) {
  for (const k of Object.keys(results)) delete results[k];
  for (let run = 0; run < RUNS; run++) {
    const nav0 = Date.now();
    await page.goto(BASE + query, { waitUntil: 'commit' });
    await page.waitForSelector('nav');
    add('load:to_sidebar_ms', Date.now() - nav0);
    await install();
    await page.waitForTimeout(500);
    await grab('load');

    // 1. Open a workspace
    const ws = page.locator('button', { hasText: /Finished|Working|Idle|Ready/ }).first();
    await armMutation();
    await ws.click();
    await page.waitForSelector('textarea');
    add('openWs:first_dom_change_ms', await readMutation());
    await page.waitForTimeout(400);
    await grab('openWs');

    // 2. Send a prompt (mock streams a showcase turn over ~4s)
    const ta = page.locator('textarea').first();
    await ta.fill('Fix the config parser test');
    await armMutation();
    await ta.press('Enter');
    add('send:first_dom_change_ms', await readMutation());
    // Type while the reply streams (S2): keystroke latency under load.
    await page.waitForTimeout(300);
    await mark();
    await ta.pressSequentially('typing while the agent streams its answer', { delay: 30 });
    const typing = await page.evaluate(() => window.__perf.events.filter((e) => e.name === 'keydown').map((e) => e.dur));
    add('typeDuringStream:max_keydown_ms', Math.max(0, ...typing));
    add('typeDuringStream:slow_keydowns', typing.length);
    await page.waitForTimeout(3500);
    await grab('sendStream');
    await ta.fill('');

    // 3. Switch to My work and back
    await armMutation();
    await page.getByRole('button', { name: 'My work' }).click();
    await page.waitForTimeout(300);
    add('mywork:first_dom_change_ms', await readMutation());
    await grab('mywork');
    await armMutation();
    await ws.click();
    await page.waitForSelector('textarea');
    add('backToWs:first_dom_change_ms', await readMutation());
    await page.waitForTimeout(300);
    await grab('backToWs');

    // 4. Home
    await armMutation();
    await page.getByRole('button', { name: 'Home' }).click();
    await page.waitForTimeout(300);
    add('home:first_dom_change_ms', await readMutation());
    await grab('home');
  }
  const out = {};
  for (const [k, v] of Object.entries(results)) out[k] = median(v);
  all[scenario] = out;
  }
  return JSON.stringify(all, null, 1);
}
