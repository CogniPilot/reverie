/**
 * @fileoverview Claude's `/resume` title belongs to Claude unless the user chose one.
 *
 * `--name` sets the prompt-box label, the `/resume` picker entry and the terminal
 * title, and a pinned title stops Claude generating its own. Pinning the
 * `w1-myapp` placeholder therefore listed every conversation of a case under the
 * same name in `/resume`. Only a manual name is pinned now (`cliPinnedName`), and
 * a rename reaches the transcript as a `custom-title` row.
 */

import { describe, expect, it } from 'vitest';
import { Session } from '../src/session.js';

type RespawnOptionsProbe = { _buildRespawnPaneOptions(): { name?: string; cliName?: string } };

describe('Session.cliPinnedName', () => {
  it('pins nothing for a placeholder, so Claude titles the conversation itself', () => {
    const session = new Session({ workingDir: '/tmp', name: 'w1-demo' });
    expect(session.cliPinnedName).toBeUndefined();
    const options = (session as unknown as RespawnOptionsProbe)._buildRespawnPaneOptions();
    // The tab keeps its name; only the CLI flag is withheld.
    expect(options.name).toBe('w1-demo');
    expect(options.cliName).toBeUndefined();
  });

  it('pins nothing for an auto name, whose cut of the prompt Claude beats', () => {
    const session = new Session({ workingDir: '/tmp', name: 'w1-demo' });
    expect(session.applyAutoName('fix the login redirect')).toBe(true);
    expect(session.cliPinnedName).toBeUndefined();
  });

  it('pins a name the user chose, at creation or by a rename', () => {
    expect(new Session({ workingDir: '/tmp', name: 'msgtest-worker' }).cliPinnedName).toBe('msgtest-worker');

    const renamed = new Session({ workingDir: '/tmp', name: 'w1-demo' });
    renamed.name = '登录修复';
    expect(renamed.cliPinnedName).toBe('登录修复');
    expect((renamed as unknown as RespawnOptionsProbe)._buildRespawnPaneOptions().cliName).toBe('登录修复');
  });
});
