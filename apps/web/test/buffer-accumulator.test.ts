import { describe, expect, it } from 'vitest';
import Fastify from 'fastify';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { FrontTerminalRecording, stageReplayCapture, terminalRecording } from '../src/rust-front/terminal-recording.js';
import type { FrontChannel } from '../src/rust-front/front.js';
import { startBehindFront } from './helpers/front.js';

describe('Rust terminal recording', () => {
  it('keeps the session buffer API across append, replace, and clear', () => {
    const buffer = new (nativeOffice().OfficeTerminalBuffer)(1000, 800);
    expect(buffer.value).toBe('');
    expect(buffer.length).toBe(0);
    buffer.append('hello');
    buffer.append('');
    buffer.append(' world');
    expect(buffer.value).toBe('hello world');
    expect(buffer.length).toBe(11);
    expect(buffer.tail(5)).toBe('world');
    expect(buffer.tail(100)).toBe('hello world');
    buffer.replace('goodbye');
    expect(buffer.value).toBe('goodbye');
    buffer.clear();
    expect(buffer.value).toBe('');
    expect(buffer.length).toBe(0);
  });

  it('trims to a line boundary across native appends', () => {
    const buffer = new (nativeOffice().OfficeTerminalBuffer)(10, 6);
    buffer.append('old-data');
    buffer.append('\nxyz');
    expect(buffer.value).toBe('xyz');
    expect(buffer.length).toBe(3);
    buffer.replace('discard\nabcde');
    expect(buffer.value).toBe('\nabcde');
  });

  it('preserves UTF-16 code units across the Node boundary', () => {
    const buffer = new (nativeOffice().OfficeTerminalBuffer)(16, 12);
    buffer.append('hé\ud83d');
    buffer.append('\ude42\0\ud800');
    expect(buffer.length).toBe(6);
    expect(buffer.value).toBe('hé🙂\0\ud800');
    expect(buffer.tail(3)).toBe('\ude42\0\ud800');
  });

  it('trims startup once for the current direct recording watch', async () => {
    const buffer = new (nativeOffice().OfficeTerminalBuffer)(100, 50);
    const stale = buffer.watchClaudeStartup()!;
    const canceled = stale.wait();
    const current = buffer.watchClaudeStartup()!;
    stale.cancel();
    expect(await canceled).toBe(false);

    const ready = current.wait();
    buffer.append(' \x1b[');
    buffer.append('H❯\ud800');
    expect(await ready).toBe(true);
    expect(buffer.value).toBe('❯\ud800');
    expect(await current.wait()).toBe(false);
  });

  it('prepares a replay from the recording observed before a clear', async () => {
    const office = nativeOffice();
    const buffer = new office.OfficeTerminalBuffer(100, 50);
    const request = new office.OfficeTerminalReplay({}, 1000, 100);
    buffer.append('frame before clear');
    const pending = request.compose({
      remote: false, usesMux: false, collapseRedraws: false,
    }, buffer);
    buffer.replace('frame after clear');
    expect((await pending).terminalBuffer).toBe('frame before clear');
    expect(buffer.value).toBe('frame after clear');
  });

  it('reads a direct response from the original blocks while terminal output continues', async () => {
    const office = nativeOffice();
    const buffer = new office.OfficeTerminalBuffer(100_000, 80_000);
    buffer.replace('› request\nBefore replacement\ud800');
    const pending = office.officeReadPaneResponse(false, undefined, buffer);
    buffer.replace('› next\nNext answer');
    expect(JSON.parse(await pending)).toEqual({ text: 'Before replacement\ud800', timestamp: '', hasContext: true });
    expect(buffer.value).toBe('› next\nNext answer');
    expect(() => office.officeReadPaneResponse(true, 'second recording', buffer)).toThrow();
  });

  it.runIf(process.platform === 'linux')('holds paired recordings in the front across split writes and replay', async () => {
    const app = Fastify();
    let front: FrontChannel | undefined;
    let port = 0;
    let recording: FrontTerminalRecording;
    let streamAllowed = true;
    let stagedCapture: number | undefined;
    const visible = {
      capture: { text: 'pane \ud800', cols: 80, rows: 24, historyLines: 60 },
      remote: false, usesMux: false, collapseRedraws: false,
    };
    app.get('/api/sessions/fixture/output', (req, reply) => {
      if (req.headers.authorization !== 'Fixture allowed') return reply.code(403).send({ success: false });
      const snapshot = recording.openSnapshot();
      if (snapshot) reply.header('x-reverie-recorded-output', snapshot.id);
      return { success: true, data: { textOutput: '', messages: [], errorBuffer: '' } };
    });
    app.get('/api/sessions/fixture/last-response', (req, reply) => {
      if (req.headers.authorization !== 'Fixture allowed') return reply.code(403).send({ success: false });
      expect(req.headers['x-reverie-terminal-response']).toBe('1');
      expect(req.headers['x-reverie-recorded-response']).toBeUndefined();
      const { source } = req.query as { source?: string };
      if (source === 'file') return { success: true, data: { text: 'from file' } };
      const snapshot = source === 'empty' ? 'empty' : recording.handoffSnapshot(() => source !== 'retired');
      if (snapshot === 'stale') return { success: true, data: { text: '' } };
      recording.clear();
      reply.header('x-reverie-recorded-response', snapshot);
      reply.header('Server-Timing', 'capture;dur=1.0');
      return { success: true, data: { full: true } };
    });
    app.get('/api/sessions/fixture/terminal', (req, reply) => {
      if (req.headers.authorization !== 'Fixture allowed') return reply.code(403).send({ success: false });
      expect(req.headers['x-reverie-terminal-replay']).toBe('1');
      const snapshot = recording.openSnapshot();
      recording.clear();
      reply.header('x-reverie-recorded-replay', snapshot?.id ?? 'empty');
      if (stagedCapture !== undefined) reply.header('x-reverie-recorded-capture', stagedCapture);
      reply.header('Server-Timing', 'capture;dur=1.0');
      return {
        success: true,
        data: {
          query: req.query, historyLimit: 1_000, maxUnits: 160_000, status: 'idle',
          ...visible,
        },
      };
    });
    app.get('/api/sessions/fixture/terminal/stream', (req, reply) => {
      if (!streamAllowed || req.headers.authorization !== 'Fixture allowed')
        return reply.code(403).send({ success: false });
      expect(req.headers['x-reverie-terminal-view']).toBe('1');
      return reply.header('x-reverie-terminal-view', recording.selectDisplay()).code(204).send();
    });
    try {
      await startBehindFront({ async start(channel) {
        front = channel;
        await app.ready();
        port = await channel.bind('main', { host: '127.0.0.1', port: 0, tls: false });
        channel.accepting('main', app.server);
        channel.serviceReady();
      } });
      const office = nativeOffice();
      const buffer = terminalRecording(160_000, 120_000);
      const local = new office.OfficeTerminalBuffer(160_000, 120_000);
      if (!(buffer instanceof FrontTerminalRecording)) throw new Error('Test did not attach the recording owner');
      recording = buffer;
      const text = `${'x'.repeat(12_287)}🙂\0\ud800\n${'é'.repeat(125_000)}`;
      buffer.replace(text);
      local.replace(text);
      expect(buffer.value).toBe(text);
      expect(buffer.tail(25_000)).toBe(local.tail(25_000));

      const output = `http://127.0.0.1:${port}/api/sessions/fixture/output`;
      expect((await fetch(output)).status).toBe(403);
      const admitted = await fetch(output, { headers: { authorization: 'Fixture allowed' } });
      expect(admitted.status).toBe(200);
      expect(admitted.headers.has('x-reverie-recorded-output')).toBe(false);
      expect(await admitted.json()).toEqual({ success: true, data: { textOutput: text, messages: [], errorBuffer: '' } });
      const extra = `\n${'s'.repeat(80_000)}🙂`;
      buffer.append(extra);
      local.append(extra);
      expect(buffer.value).toBe(local.value);

      const terminal = `http://127.0.0.1:${port}/api/sessions/fixture/terminal`;
      expect((await fetch(terminal, { headers: { 'x-reverie-terminal-replay': '1' } })).status).toBe(403);
      const replay = await fetch(terminal, { headers: { authorization: 'Fixture allowed', 'x-reverie-terminal-replay': 'other' } });
      expect(replay.status).toBe(200);
      expect(replay.headers.has('x-reverie-recorded-replay')).toBe(false);
      expect(replay.headers.get('server-timing')).toMatch(/^capture;dur=1\.0, prepare;dur=\d+\.\d, total;dur=\d+\.\d$/);
      const expected = await new office.OfficeTerminalReplay({}, 1_000, 160_000).compose(visible, local);
      expect(await replay.json()).toEqual({ success: true, data: { ...expected, status: 'idle' } });
      expect(buffer.length).toBe(0);

      buffer.replace(local.value);
      const short = await fetch(`${terminal}?tail=4096`, { headers: { authorization: 'Fixture allowed' } });
      const fromSnapshot = await new office.OfficeTerminalReplay({ tail: '4096' }, 1_000, 160_000).compose(visible, local);
      expect(fromSnapshot.terminalBuffer).toEqual(expected.terminalBuffer.slice(-4096));
      expect(await short.json()).toEqual({ success: true, data: { ...fromSnapshot, status: 'idle' } });
      expect(buffer.length).toBe(0);

      const large = `${'stage-capture\r\n'.repeat(22_000)}FINAL_STAGED_ROW`;
      stagedCapture = await stageReplayCapture(large, () => true);
      expect(stagedCapture).toBeGreaterThan(0);
      const staged = await fetch(terminal, { headers: { authorization: 'Fixture allowed', 'x-reverie-recorded-capture': '9999' } });
      expect(staged.status).toBe(200);
      expect(staged.headers.has('x-reverie-recorded-capture')).toBe(false);
      expect((await staged.json()).data.terminalBuffer).toContain('FINAL_STAGED_ROW');

      stagedCapture = await stageReplayCapture(large, () => true);
      const tail = await fetch(`${terminal}?full=1&tail=4096`, { headers: { authorization: 'Fixture allowed' } });
      const data = (await tail.json()).data;
      expect(data).toMatchObject({ source: 'mux-full-history', fullSize: large.length, truncationReason: 'capped' });
      expect(data.terminalBuffer).toBe(large.slice(-4096).replace(/^[^\n]*\n/, ''));

      const lastResponse = terminal.replace(/terminal$/, 'last-response');
      buffer.replace('› request\nBefore replacement\ud800\n› follow-up');
      const headers = { authorization: 'Fixture allowed', 'x-reverie-terminal-response': 'other', 'x-reverie-recorded-response': '42' };
      expect((await fetch(lastResponse, { headers: { 'x-reverie-terminal-response': '1' } })).status).toBe(403);
      const fromFile = await fetch(`${lastResponse}?source=file`, { headers });
      expect(await fromFile.json()).toEqual({ success: true, data: { text: 'from file' } });
      const retired = await fetch(`${lastResponse}?source=retired`, { headers });
      expect(await retired.json()).toEqual({ success: true, data: { text: '' } });
      const transcript = await fetch(lastResponse, { headers });
      expect(transcript.status).toBe(200);
      expect(transcript.headers.has('x-reverie-recorded-response')).toBe(false);
      expect(transcript.headers.get('server-timing')).toMatch(/^capture;dur=1\.0, prepare;dur=\d+\.\d, total;dur=\d+\.\d$/);
      expect(await transcript.json()).toMatchObject({ success: true, data: {
        text: 'Before replacement\ud800', timestamp: '', hasContext: true,
        messages: [{ role: 'user' }, { role: 'assistant' }, { role: 'user' }],
      } });
      expect(buffer.length).toBe(0);
      const empty = await fetch(`${lastResponse}?source=empty`, { headers });
      expect(await empty.json()).toEqual({ success: true, data: { text: '', timestamp: '', hasContext: false, messages: [] } });

      const streamUrl = `${terminal}/stream?view=browser`;
      expect((await fetch(streamUrl, { headers: { 'x-reverie-terminal-view': '1' } })).status).toBe(403);
      const abort = new AbortController();
      try {
        const stream = await fetch(streamUrl, {
          headers: { authorization: 'Fixture allowed', 'x-reverie-terminal-view': 'forged' },
          signal: AbortSignal.any([abort.signal, AbortSignal.timeout(8000)]),
        });
        expect(stream.headers.has('x-reverie-terminal-view')).toBe(false);
        expect(stream.headers.get('content-type')).toBe('text/event-stream');
        const frames = stream.body!.pipeThrough(new TextDecoderStream()).getReader();
        let wire = '';
        const nextEvent = async (prefix: string) => {
          while (!wire.includes(prefix)) {
            const chunk = await frames.read();
            if (chunk.done) throw new Error(`Terminal stream closed before ${prefix}`);
            wire += chunk.value;
          }
        };
        await nextEvent('event: ready');
        buffer.append('live🙂\0\ud800');
        await nextEvent('data: {"data":"live🙂\\u0000\\ud800"}');
        buffer.clear();
        await nextEvent('event: refresh');
        streamAllowed = false;
        while (!(await frames.read()).done) {
          // A timed-out check fails through the outer abort, rather than appearing as a clean close.
        }
      } finally {
        abort.abort();
      }
    } finally {
      front?.unbind('main');
      await app.close();
      await front?.finish(10_000);
    }
  });
});
