import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { JSDOM } from 'jsdom';
import { describe, expect, it, vi } from 'vitest';

const html = readFileSync(new URL('../src/web/public/company-plans.html', import.meta.url), 'utf8');
const source = html.slice(html.indexOf('function planMoveProgressLabel('), html.indexOf('// Codex banked resets:'));
const move = {
  id: 'original-move',
  employeeId: 'existing-employee',
  oldSession: 'original-session',
  newSession: 'recorded-destination',
  name: 'Casey',
  phase: 'starting',
};

function harness() {
  const dom = new JSDOM(html, { pretendToBeVisual: true, url: 'https://plans-fixture.test/' });
  const request = vi.fn().mockResolvedValue([move]);
  const show = vi.fn();
  const context = {
    B: { planBurn: [] as unknown[] | undefined },
    document: dom.window.document,
    window: dom.window,
    planMoveActivityBusy: false,
    planMoveActivityScope: {},
    planMoveRequest: request,
    showPlanMoveProgress: show,
  };
  const refresh = vm.runInNewContext(source + '\nrefreshPlanMoveActivity', context) as () => Promise<void>;
  const panel = dom.window.document.getElementById('planMoveActivity')!;
  const list = panel.querySelector('[data-move-activity-list]')!;
  return { dom, request, show, context, refresh, panel, list };
}

describe('background plan move feedback', () => {
  it('does not read move activity before the feed offers plan visibility', async () => {
    const h = harness();
    try {
      h.context.B.planBurn = undefined;
      await h.refresh();
      expect(h.request).not.toHaveBeenCalled();
      expect(h.panel.hidden).toBe(true);
      expect(h.list.textContent).toBe('');
      h.context.B.planBurn = [];
      await h.refresh();
      expect(h.request).toHaveBeenCalledTimes(1);
      expect(h.list.textContent).toContain('Casey');
    } finally {
      h.dom.window.close();
    }
  });

  it.each(['resolve', 'reject'])('discards an in-flight %s after plan visibility changes', async (outcome) => {
    const h = harness();
    try {
      await h.refresh();
      let resolve!: (value: unknown) => void;
      let reject!: (error: Error) => void;
      h.request.mockReturnValueOnce(
        new Promise((done, fail) => {
          resolve = done;
          reject = fail;
        })
      );
      const pending = h.refresh();
      h.context.B.planBurn = undefined;
      await h.refresh();
      expect(h.panel.hidden).toBe(true);
      expect(h.list.textContent).toBe('');
      h.context.B.planBurn = [];
      if (outcome === 'resolve') resolve([move]);
      else reject(new Error('offline'));
      await pending;
      expect(h.panel.hidden).toBe(true);
      expect(h.list.textContent).toBe('');
      expect(h.context.planMoveActivityBusy).toBe(false);
      expect(h.request).toHaveBeenCalledTimes(2);
      await h.refresh();
      expect(h.list.textContent).toContain('Casey');
    } finally {
      h.dom.window.close();
    }
  });

  it('does not reopen a retained inspector button after visibility is lost', async () => {
    const h = harness();
    try {
      const dialog = h.dom.window.document.getElementById('moveDlg') as HTMLDialogElement;
      dialog.showModal = vi.fn();
      await h.refresh();
      const button = h.list.querySelector('button')!;
      h.context.B.planBurn = undefined;
      await h.refresh();
      button.click();
      expect(dialog.showModal).not.toHaveBeenCalled();
      expect(h.show).not.toHaveBeenCalled();
    } finally {
      h.dom.window.close();
    }
  });

  it.each(['owed', 'unconfirmed'])('keeps completed-but-%s handoffs among active operations', async (handoffState) => {
    const h = harness();
    try {
      const finished = Array.from({ length: 6 }, (_, i) => ({ ...move, id: 'finished-' + i, phase: 'completed' }));
      h.request.mockResolvedValue([...finished, { ...move, phase: 'completed', handoffState }]);
      await h.refresh();
      expect(h.panel.textContent).toContain('1 move in progress or held');
      const pending = h.list.querySelector('[data-move-id="original-move"]');
      expect(pending?.textContent).toContain('handoff');
      expect(pending?.textContent).not.toContain('Plan moved');
    } finally {
      h.dom.window.close();
    }
  });

  it('restores activity from the service with no open dialog or move submission', async () => {
    const h = harness();
    try {
      await h.refresh();
      expect(h.panel.hidden).toBe(false);
      expect(h.list.textContent).toContain('Casey: Starting the destination');
      expect(h.panel.textContent).toContain('1 move in progress or held');
      expect(h.request.mock.calls).toEqual([['/api/plans/moves/recent']]);
      expect(h.show).not.toHaveBeenCalled();
      const button = h.list.querySelector('button')!;
      button.focus();
      await h.refresh();
      expect(h.list.querySelector('button')).toBe(button);
      expect(h.dom.window.document.activeElement).toBe(button);
      h.request.mockResolvedValue([{ ...move, phase: 'completed' }]);
      await h.refresh();
      expect(h.list.textContent).toContain('Casey: Plan moved');
      expect(h.dom.window.document.activeElement?.getAttribute('data-move-id')).toBe(move.id);
      expect(h.request.mock.calls.every(([path]) => path === '/api/plans/moves/recent')).toBe(true);
    } finally {
      h.dom.window.close();
    }
  });

  it('shows a held operation honestly and opens only its original progress view', async () => {
    const h = harness();
    try {
      const held = { ...move, phase: 'recovery-required', error: '<provider> composer unconfirmed' };
      h.request.mockResolvedValue([held]);
      await h.refresh();
      expect(h.list.textContent).toContain('Recovery required');
      expect(h.list.textContent).toContain(held.error);
      expect(h.list.querySelector('provider')).toBeNull();
      const dialog = h.dom.window.document.getElementById('moveDlg') as HTMLDialogElement;
      dialog.showModal = () => dialog.setAttribute('open', '');
      h.list.querySelector<HTMLButtonElement>('button')!.click();
      expect(h.show).toHaveBeenCalledTimes(1);
      expect(h.show.mock.calls[0][0] === dialog).toBe(true);
      expect(h.show.mock.calls[0][1]).toBe(held);
      expect(h.show.mock.calls[0][2]).toBe('Casey');
      expect(h.request).toHaveBeenCalledTimes(1);
    } finally {
      h.dom.window.close();
    }
  });

  it('retains last known progress on a failed read and resumes automatically', async () => {
    const h = harness();
    try {
      await h.refresh();
      h.request.mockRejectedValue(new Error('offline'));
      await h.refresh();
      expect(h.list.textContent).toContain('Starting the destination');
      expect(h.panel.textContent).toContain('Last known progress is retained');
      h.request.mockResolvedValue([{ ...move, phase: 'checking' }]);
      await h.refresh();
      expect(h.list.textContent).toContain('Verifying the move');
      expect(h.panel.textContent).not.toContain('unavailable');
    } finally {
      h.dom.window.close();
    }
  });

  it('clears retained employee information after authorization is lost', async () => {
    const h = harness();
    try {
      await h.refresh();
      h.request.mockRejectedValue(Object.assign(new Error('authorization lost'), { status: 403 }));
      await h.refresh();
      expect(h.panel.hidden).toBe(true);
      expect(h.list.textContent).toBe('');
      h.request.mockResolvedValue([move]);
      await h.refresh();
      expect(h.list.textContent).toContain('Casey');
    } finally {
      h.dom.window.close();
    }
  });

  it('does not overlap reads while a previous status request is pending', async () => {
    const h = harness();
    try {
      let finish: (value: unknown) => void = () => {};
      h.request.mockReturnValue(
        new Promise((resolve) => {
          finish = resolve;
        })
      );
      const pending = h.refresh();
      await h.refresh();
      expect(h.request).toHaveBeenCalledTimes(1);
      finish([move]);
      await pending;
      expect(h.context.planMoveActivityBusy).toBe(false);
    } finally {
      h.dom.window.close();
    }
  });
});
