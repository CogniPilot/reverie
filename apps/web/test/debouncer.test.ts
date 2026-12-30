import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { Debouncer } from '../src/utils/debouncer.js';

describe('Debouncer', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('fires callback after delay', () => {
    const deb = new Debouncer(100);
    const fn = vi.fn();

    deb.schedule(fn);
    expect(fn).not.toHaveBeenCalled();

    vi.advanceTimersByTime(99);
    expect(fn).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1);
    expect(fn).toHaveBeenCalledOnce();
  });

  it('resets timer when schedule() called again — only last callback fires', () => {
    const deb = new Debouncer(100);
    const fn1 = vi.fn();
    const fn2 = vi.fn();

    deb.schedule(fn1);
    vi.advanceTimersByTime(50);

    deb.schedule(fn2);
    vi.advanceTimersByTime(100);

    expect(fn1).not.toHaveBeenCalled();
    expect(fn2).toHaveBeenCalledOnce();
  });

  it('multiple rapid schedule() calls only fires the last one', () => {
    const deb = new Debouncer(100);
    const callbacks = Array.from({ length: 5 }, () => vi.fn());

    for (const cb of callbacks) {
      deb.schedule(cb);
    }

    vi.advanceTimersByTime(100);

    for (let i = 0; i < callbacks.length - 1; i++) {
      expect(callbacks[i]).not.toHaveBeenCalled();
    }
    expect(callbacks[callbacks.length - 1]).toHaveBeenCalledOnce();
  });

  it('cancel() prevents pending callback from firing', () => {
    const deb = new Debouncer(100);
    const fn = vi.fn();

    deb.schedule(fn);
    vi.advanceTimersByTime(50);
    deb.cancel();

    vi.advanceTimersByTime(100);
    expect(fn).not.toHaveBeenCalled();
  });

  it('isPending returns true when scheduled, false after fire', () => {
    const deb = new Debouncer(100);
    const fn = vi.fn();

    expect(deb.isPending).toBe(false);

    deb.schedule(fn);
    expect(deb.isPending).toBe(true);

    vi.advanceTimersByTime(100);
    expect(deb.isPending).toBe(false);
  });

  it('isPending returns false after cancel', () => {
    const deb = new Debouncer(100);

    deb.schedule(() => {});
    expect(deb.isPending).toBe(true);

    deb.cancel();
    expect(deb.isPending).toBe(false);
  });

  it('dispose() is alias for cancel()', () => {
    const deb = new Debouncer(100);
    const fn = vi.fn();

    deb.schedule(fn);
    expect(deb.isPending).toBe(true);

    deb.dispose();
    expect(deb.isPending).toBe(false);

    vi.advanceTimersByTime(100);
    expect(fn).not.toHaveBeenCalled();
  });

  it('flush() cancels pending and runs provided function immediately', () => {
    const deb = new Debouncer(100);
    const scheduled = vi.fn();
    const flushed = vi.fn();

    deb.schedule(scheduled);
    deb.flush(flushed);

    expect(flushed).toHaveBeenCalledOnce();
    expect(deb.isPending).toBe(false);

    vi.advanceTimersByTime(100);
    expect(scheduled).not.toHaveBeenCalled();
  });

  it('can be reused after firing', () => {
    const deb = new Debouncer(100);
    const fn1 = vi.fn();
    const fn2 = vi.fn();

    deb.schedule(fn1);
    vi.advanceTimersByTime(100);
    expect(fn1).toHaveBeenCalledOnce();

    deb.schedule(fn2);
    vi.advanceTimersByTime(100);
    expect(fn2).toHaveBeenCalledOnce();
  });

  it('can be reused after cancel', () => {
    const deb = new Debouncer(100);
    const fn1 = vi.fn();
    const fn2 = vi.fn();

    deb.schedule(fn1);
    deb.cancel();

    deb.schedule(fn2);
    vi.advanceTimersByTime(100);

    expect(fn1).not.toHaveBeenCalled();
    expect(fn2).toHaveBeenCalledOnce();
  });
});
