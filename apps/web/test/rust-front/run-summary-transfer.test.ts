/** Exercise the actual client against protocol replies, without substituting its transfer algorithm. */
import { afterEach, expect, it, vi } from 'vitest';
import { documentCall } from '../../src/rust-front/document-transfer.js';
import { summaryCall } from '../../src/rust-front/summary-transfer.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';
import { framed } from '../../src/rust-front/terminal-lane-framing.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';

afterEach(() => vi.restoreAllMocks());

type Transfer = { kind: string; handle?: number; offset?: number; units?: number[] | number; accepted?: boolean };

function protocol(answer: unknown, failCommit = false, confirmCommit = false) {
  const encoded = JSON.stringify(answer);
  const response = Array.from({ length: encoded.length }, (_, i) => encoded.charCodeAt(i));
  const uploaded: number[] = [];
  const releases: Transfer[] = [];
  let serial = 0;
  let commits = 0;
  vi.spyOn(terminalReads(), 'request').mockImplementation((op) => {
    const frame = framed({ version: 1, id: ++serial, op });
    expect(frame).toBeDefined();
    expect(frame!.length).toBeLessThan(65536);
    const { request } = (op as { runSummaries: { request: Transfer } }).runSummaries;
    let outcome: unknown;
    switch (request.kind) {
      case 'begin':
        outcome = { kind: 'upload', handle: 17 };
        break;
      case 'append':
        expect(request.handle).toBe(17);
        expect(request.offset).toBe(uploaded.length);
        uploaded.push(...(request.units as number[]));
        outcome = { kind: 'appended', units: uploaded.length };
        break;
      case 'commit':
        commits++;
        if (failCommit) throw new TerminalLaneFault(503, 'Synthetic lost commit reply', true);
        outcome = { kind: 'download', handle: 17, units: response.length };
        break;
      case 'inspect':
        if (!confirmCommit) throw new Error('Synthetic unavailable commit receipt');
        outcome = { kind: 'download', handle: 17, units: response.length };
        break;
      case 'part':
        outcome = { kind: 'part', units: response.slice(request.offset!, request.offset! + 4096) };
        break;
      case 'release':
        releases.push(request);
        outcome = { kind: 'released' };
        break;
      default:
        throw new Error('Unexpected transfer request');
    }
    return { runSummaries: { outcome } };
  });
  return {
    releases,
    commits: () => commits,
    uploaded: () => {
      const parts: string[] = [];
      for (let i = 0; i < uploaded.length; i += 4096) parts.push(String.fromCharCode(...uploaded.slice(i, i + 4096)));
      return JSON.parse(parts.join(''));
    },
  };
}

it('carries complete large UTF-16 requests and replies inside the unchanged frame limit', () => {
  const payload = '\uffff'.repeat(131072) + '🧪' + '\ud800';
  const request = { payload };
  const wire = protocol({ json: payload });
  expect(summaryCall(request)).toEqual({ json: payload });
  expect(wire.uploaded()).toEqual(request);
  expect(wire.releases).toEqual([{ kind: 'release', handle: 17, accepted: true }]);
});

it('releases the same known handle without acknowledging an unknown commit outcome', () => {
  const wire = protocol('complete', true);
  let failure: unknown;
  try {
    summaryCall({ registry: { kind: 'create' } });
  } catch (error) {
    failure = error;
  }
  expect(failure).toBeInstanceOf(TerminalLaneFault);
  expect((failure as TerminalLaneFault).outcomeUnknown).toBe(true);
  expect(wire.releases).toEqual([{ kind: 'release', handle: 17, accepted: false }]);
});

it('confirms a lost commit answer by reading its original receipt without repeating the commit', () => {
  const wire = protocol({ json: 'confirmed' }, true, true);
  expect(summaryCall({ synthetic: true })).toEqual({ json: 'confirmed' });
  expect(wire.commits()).toBe(1);
  expect(wire.releases).toEqual([{ kind: 'release', handle: 17, accepted: true }]);
});

it('returns unaccepted result custody when the caller rejects its decoded value', () => {
  const wire = protocol({ synthetic: 'invalid-result' });
  expect(() => documentCall('runSummaries', {}, () => { throw new Error('Synthetic rejected value'); })).toThrow('Synthetic rejected value');
  expect(wire.releases).toEqual([{ kind: 'release', handle: 17, accepted: false }]);
});
