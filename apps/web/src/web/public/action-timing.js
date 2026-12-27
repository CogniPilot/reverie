/* Local timing samples for the current tab. Never retain keys, DOM targets,
 * request URLs, messages or identifiers. Calculate percentiles only on demand. */
(() => {
  'use strict';
  const { window: win, document } = globalThis;
  if (win.ReverieTimings || !win.performance?.now) return;
  const LIMIT = 128;
  const BUDGET = 1000;
  const baselineKey = 'reverie:action-p95-v1';
  const actions = new Map([
    ['key', 'Key to frame'],
    ['edit', 'Edit to frame'],
    ['click', 'Click to frame'],
    ['room', 'Switch conversation'],
    ['terminalView', 'Show terminal to frame'],
    ['chatView', 'Return to chat to frame'],
    ['send', 'Send message'],
    ['wake', 'Wake request'],
    ['queue', 'Queue terminal input'],
    ['ack', 'Settle terminal input'],
    ['backlog', 'Wait for input dispatch'],
    ['chatrooms', 'Chat API'],
    ['sessions', 'Sessions API'],
    ['company', 'Company API'],
    ['board', 'Board API'],
    ['owner', 'Account API'],
    ['other', 'Other API'],
  ]);
  const requests = new Set(['chatrooms', 'sessions', 'company', 'board', 'owner']);
  const history = new Map();
  const pending = new Set();
  const now = () => win.performance.now();
  let since = 0;
  let epoch = 0;
  let frames = [];
  let reference = {};
  try {
    const values = JSON.parse(win.sessionStorage.getItem(baselineKey));
    for (const name of actions.keys()) {
      const value = values?.[name];
      if (Number.isFinite(value) && value > 0) reference[name] = value;
    }
  } catch {
    /* A private tab can use in-memory comparisons. */
  }

  function record(name, elapsed) {
    if (document.hidden || !Number.isFinite(elapsed) || elapsed < 0) return;
    let samples = history.get(name);
    if (!samples) {
      samples = { values: [], next: 0 };
      history.set(name, samples);
    }
    samples.values[samples.next] = elapsed;
    samples.next = (samples.next + 1) % LIMIT;
  }

  // A timer closes only once. A reset or a hidden tab invalidates late replies.
  function begin(name) {
    if (document.hidden || !actions.has(name)) return;
    const ticket = { name, start: now() };
    if (pending.size === LIMIT) pending.delete(pending.values().next().value);
    pending.add(ticket);
    return () => {
      if (pending.delete(ticket)) record(name, now() - ticket.start);
    };
  }

  // Journal times survive a reload. A previous page's backlog, a hidden tab
  // or a wall-clock adjustment must not masquerade as a slow interaction.
  function dispatched(createdAt) {
    const start = createdAt - win.performance.timeOrigin;
    if (start >= since) record('backlog', now() - start);
  }

  function snapshot() {
    const rows = [];
    const time = now();
    const waiting = new Map();
    for (const { name, start } of pending.values()) {
      if (time - start > BUDGET) waiting.set(name, (waiting.get(name) || 0) + 1);
    }
    for (const [name, label] of actions) {
      const values = history.get(name)?.values;
      if (!values && !waiting.has(name) && !reference[name]) continue;
      const sorted = values ? [...values].sort((a, b) => a - b) : [];
      const percentile = (p) => sorted[Math.ceil(sorted.length * p) - 1] ?? null;
      const p95 = percentile(0.95);
      rows.push({
        name,
        label,
        count: sorted.length,
        median: percentile(0.5),
        p95,
        worst: sorted.at(-1) ?? null,
        slow: sorted.filter((v) => v > BUDGET).length,
        waiting: waiting.get(name) || 0,
        baseline: reference[name] ?? null,
        speedup: reference[name] && p95 > 0 ? reference[name] / p95 : null,
      });
    }
    return rows;
  }

  function invalidate() {
    epoch++;
    since = now();
    frames = [];
    pending.clear();
  }

  function reset() {
    invalidate();
    history.clear();
  }

  function baseline(save) {
    const next = {};
    if (save) {
      for (const { name, p95 } of snapshot()) if (p95 > 0) next[name] = p95;
      if (!Object.keys(next).length) return;
      reset();
    }
    reference = next;
    try {
      if (save) win.sessionStorage.setItem(baselineKey, JSON.stringify(next));
      else win.sessionStorage.removeItem(baselineKey);
    } catch {
      /* No storage access is required to time actions. */
    }
  }

  // Batch an entire typing burst behind one frame and task. The event timestamp
  // includes time spent waiting for the main thread. A frame is an opportunity
  // to paint, not proof that a remote operation completed.
  function frame(event) {
    if (document.hidden || !event.isTrusted || frames.length >= LIMIT) return;
    if (event.target?.closest?.('.ca-timings')) return;
    const start = event.timeStamp > 1e12 ? event.timeStamp - win.performance.timeOrigin : event.timeStamp;
    if (!Number.isFinite(start) || start < since || start > now()) return;
    const name = event.type === 'keydown' ? 'key' : event.type === 'input' ? 'edit' : 'click';
    enqueueFrame(name, start);
  }

  function view(name) {
    if (document.hidden || !win.requestAnimationFrame || frames.length >= LIMIT) return;
    if (name === 'terminalView' || name === 'chatView') enqueueFrame(name, now());
  }

  function enqueueFrame(name, start) {
    if (frames.push({ name, start }) !== 1) return;
    const generation = epoch;
    win.requestAnimationFrame(() => {
      if (generation !== epoch) return;
      const batch = frames;
      frames = [];
      win.setTimeout(() => {
        if (generation !== epoch) return;
        const end = now();
        for (const sample of batch) record(sample.name, end - sample.start);
      }, 0);
    });
  }

  function resource(entry) {
    if (document.hidden || entry.startTime < since || !['fetch', 'xmlhttprequest'].includes(entry.initiatorType))
      return;
    const prefix = win.location.origin + '/api/';
    if (!entry.name.startsWith(prefix)) return;
    const path = entry.name.slice(prefix.length).split(/[?#]/, 1)[0];
    if (/(?:^|\/)(?:stream|events|wait|wait-output)$/.test(path)) return;
    const group = path.split('/', 1)[0];
    record(requests.has(group) ? group : 'other', entry.duration);
  }

  document.addEventListener('visibilitychange', invalidate);
  win.addEventListener('pagehide', invalidate);
  if (win.requestAnimationFrame) {
    for (const type of ['click', 'keydown', 'input'])
      document.addEventListener(type, frame, { capture: true, passive: true });
  }
  try {
    const observer = new win.PerformanceObserver((list) => {
      for (const entry of list.getEntries()) resource(entry);
    });
    observer.observe({ type: 'resource', buffered: true });
  } catch {
    /* Resource Timing is optional. No fetch interception. */
  }

  function show(shell) {
    shell.doc.querySelector('.ca-timings')?.close();
    const dialog = shell.el('dialog', 'ca-dialog ca-timings');
    dialog.setAttribute('aria-label', 'Action timings');
    const report = shell.el('div', 'ca-timings-scroll');
    const summary = shell.el('p', 'ca-timings-status');
    summary.setAttribute('role', 'status');
    const toolbar = shell.el('div', 'ca-timings-actions');
    const refresh = shell.button('ca-btn', 'Refresh', null, { text: 'Refresh' });
    const save = shell.button('ca-btn', 'Set baseline', null, { text: 'Set baseline' });
    const clear = shell.button('ca-btn', 'Clear baseline', null, { text: 'Clear baseline' });
    const close = shell.button('ca-btn', 'Close', null, { text: 'Close' });
    const render = () => {
      const rows = snapshot();
      const slow = rows.reduce((n, r) => n + r.slow, 0);
      const waiting = rows.reduce((n, r) => n + r.waiting, 0);
      summary.textContent = rows.length
        ? `${slow} samples over 1 s · ${waiting} still waiting over 1 s`
        : 'Use the Office to collect your first samples.';
      save.disabled = !rows.some((r) => r.p95 > 0);
      clear.hidden = !rows.some((r) => r.baseline !== null);
      report.replaceChildren();
      if (!rows.length) return;
      const table = shell.el('table');
      table.setAttribute('aria-label', 'Action durations in milliseconds');
      const header = table.createTHead().insertRow();
      for (const title of ['Action', 'Count', 'Median', 'P95', 'Max', 'Over 1 s', 'Prior P95', 'Speed']) {
        const cell = shell.el('th', '', title);
        cell.scope = 'col';
        header.append(cell);
      }
      const body = table.createTBody();
      const ms = (value) => (value === null ? '—' : value < 1 ? '<1' : String(Math.round(value)));
      for (const row of rows) {
        const line = body.insertRow();
        const name = shell.el('th', '', row.label);
        name.scope = 'row';
        line.append(name);
        for (const value of [
          row.count,
          ms(row.median),
          ms(row.p95),
          ms(row.worst),
          row.slow,
          ms(row.baseline),
          row.speedup === null ? '—' : `${row.speedup.toFixed(2)}×`,
        ])
          line.insertCell().textContent = String(value);
        if (row.slow || row.waiting) line.classList.add('is-slow');
      }
      report.append(table);
    };
    refresh.onclick = render;
    save.onclick = () => {
      baseline(true);
      render();
    };
    clear.onclick = () => {
      baseline(false);
      render();
    };
    close.onclick = () => dialog.close();
    toolbar.append(refresh, save, clear, close);
    dialog.append(
      shell.el('h2', '', 'Action timings'),
      summary,
      report,
      shell.el(
        'p',
        'ca-dialog-note',
        'Milliseconds for the latest 128 samples per row in this tab. Frame times estimate the next paint. Actions include unsuccessful attempts. API times include background requests.'
      ),
      shell.el(
        'p',
        'ca-dialog-note',
        'P95 covers 95% of samples. Set a baseline to start a fresh comparison in this tab. Repeat the same actions to see the speed change. The goal is 10×.'
      ),
      toolbar
    );
    dialog.addEventListener('close', () => dialog.remove(), { once: true });
    shell.doc.body.append(dialog);
    render();
    dialog.showModal();
    close.focus();
  }

  function samples(name) {
    return history.get(name)?.values.slice() ?? [];
  }

  win.ReverieTimings = Object.freeze({ begin, view, snapshot, samples, baseline, reset, dispatched, show });
})();
