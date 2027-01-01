import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { MuxSession } from '../../src/mux-interface.js';
import { StateStore } from '../../src/state-store.js';
import type { SessionState } from '../../src/types/session.js';

/** Round-trip a saved row through the same store and recovery plan as Office startup. */
export function survivingPaneConfig(mux: MuxSession, saved: SessionState) {
  const dir = mkdtempSync(join(tmpdir(), 'pane-restore-'));
  try {
    const path = join(dir, 'state.json');
    const store = new StateStore(path);
    store.setSession(saved.id, saved);
    store.flush();
    const recovered = new StateStore(path).planSurvivingPane(mux);
    if (!recovered?.saved) throw new Error('No retained session for the selected pane');
    return recovered.config;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
