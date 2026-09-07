async (page) => {
  const BASE = 'http://localhost:4173/index.browser.html';
  const RUNS = 3;
  // light = the mock's showcase turn; stress = 100 markdown-heavy pairs seeded
  // and a 300-token streamed answer (see src/lib/stress.mock.ts).
  // fixture / stressBlocks = long-session scenarios: the exported real page
  // (`public/bench-fixtures/long-session.json`, ~216 blocks) and a synthetic
  // 60×40 = 2400-block transcript. `&full=1` ships full blocks (old wire);
  // without it the snapshot is light and details load on expand.
  // Override with page.__scenarios (a {name: query} object) to run a subset.
  const SCENARIOS = page.__scenarios ?? {
    light: '',
    stress: '?stress=100&tokens=300&cadence=16',
    fixtureFull: '?fixture=long-session&full=1',
    fixture: '?fixture=long-session',
    stressBlocksFull: '?stress=60&blocks=40&full=1',
    stressBlocks: '?stress=60&blocks=40',
  };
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
  // Time from arm to the transcript being painted (a rendered markdown block
  // or a step-section header exists and is laid out).
  const sinceArm = () => page.evaluate(() => Math.round(performance.now() - window.__mut.t0));
  // rAF frame gaps: catches the 20-50 ms stalls the longtask observer (>50 ms)
  // misses. `dropped` = frames that took >32 ms (2+ vsyncs at 60 Hz).
  const armFrames = () => page.evaluate(() => {
    window.__fr = { on: true, n: 0, max: 0, dropped: 0, t0: performance.now(), last: performance.now() };
    const tick = (t) => { const f = window.__fr; if (!f.on) return; const gap = t - f.last; f.last = t; f.n++; if (gap > f.max) f.max = gap; if (gap > 32) f.dropped++; requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
  });
  const readFrames = () => page.evaluate(() => { const f = window.__fr; f.on = false; const ms = performance.now() - f.t0; return { max: Math.round(f.max), dropped: f.dropped, fps: Math.round((f.n / ms) * 1000), ms: Math.round(ms) }; });
  const TRANSCRIPT = '.markdown-content, [data-work-section]';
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

  // Scroll the transcript bottom → top in ~10 wheel steps; count rAF frames
  // over the elapsed time (fps) and long tasks during it.
  const scrollTest = async () => {
    const box = await page.locator(TRANSCRIPT).first().locator('xpath=ancestor::*[contains(@class,"overflow-y-auto")]').first().boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await mark();
    await armFrames();
    const total = await page.evaluate((sel) => { const el = document.querySelector(sel).closest('.overflow-y-auto'); return el.scrollHeight - el.clientHeight; }, TRANSCRIPT);
    const steps = 10;
    for (let i = 0; i < steps; i++) {
      await page.mouse.wheel(0, -Math.ceil(total / steps));
      await page.waitForTimeout(80);
    }
    const r = await readFrames();
    add('scroll:fps', r.fps);
    add('scroll:max_frame_gap_ms', r.max);
    add('scroll:dropped_frames', r.dropped);
    await grab('scroll');
  };

  // Expand the last turn's work section (if collapsed) and its first tool
  // step; time to the detail body being visible.
  const expandTest = async () => {
    const section = page.locator('[data-work-section]').last();
    await section.scrollIntoViewIfNeeded();
    const wasOpen = (await section.getAttribute('data-open')) === 'true';
    if (!wasOpen) {
      await armMutation();
      await section.locator('button').first().click();
      await section.locator('[data-step]').first().waitFor();
      add('expandSection:visible_ms', await sinceArm());
      await page.waitForTimeout(200);
      await grab('expandSection');
    }
    const step = section.locator('[data-step="tool"]').first();
    await armMutation();
    await step.locator('button').first().click();
    // A light step shows a spinner while `chatBlockDetail` loads: wait for the
    // payload itself, not the container.
    const detail = step.locator('[data-step-detail]');
    await detail.waitFor();
    await page.waitForFunction((el) => !el.querySelector('.animate-spin'), await detail.elementHandle());
    add('expandStep:detail_visible_ms', await sinceArm());
    await page.waitForTimeout(200);
    await grab('expandStep');
  };

  const all = {};
  for (const [scenario, query] of Object.entries(SCENARIOS)) {
  const long = /fixture|blocks/i.test(scenario);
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
    await armFrames();
    await ws.click();
    await page.waitForSelector('textarea');
    add('openWs:first_dom_change_ms', await readMutation());
    if (long) {
      await page.waitForSelector(TRANSCRIPT, { timeout: 60_000 });
      add('openWs:transcript_painted_ms', await sinceArm());
    }
    await page.waitForTimeout(long ? 1200 : 400);
    const fr = await readFrames();
    add('openWs:max_frame_gap_ms', fr.max);
    add('openWs:dropped_frames', fr.dropped);
    await grab('openWs');

    if (long) {
      await scrollTest();
      await expandTest();
      // Long transcripts also pay on every hide/show (Activity) and unmount.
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
      await armMutation();
      await page.getByRole('button', { name: 'Home' }).click();
      await page.waitForTimeout(300);
      add('home:first_dom_change_ms', await readMutation());
      await grab('home');
      continue;
    }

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
