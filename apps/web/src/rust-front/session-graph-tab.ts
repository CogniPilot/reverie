/** A view of the original graph's tab; every observation comes from the owner. */
import type { NativeSessionTab } from '../owner-auth/native-module.js';
import type { SessionColor, SessionNameSource } from '../types/session.js';
import { textFromUnits, units } from './document-transfer.js';
import { numberFromWire, scalar } from './wire-number.js';

type Call = (request: Record<string, unknown>) => Record<string, unknown>;
function boolean(value: unknown): boolean {
  if (typeof value !== 'boolean') throw new Error('Invalid session tab flag');
  return value;
}

export class FrontSessionTab implements NativeSessionTab {
  constructor(private readonly call: Call) {}
  private read(): Record<string, unknown> {
    const reply = this.call({ kind: 'read' });
    if (reply.kind !== 'tab' || reply.value === null || typeof reply.value !== 'object' || Array.isArray(reply.value))
      throw new Error('Invalid session tab snapshot');
    return reply.value as Record<string, unknown>;
  }
  private done(request: Record<string, unknown>): void {
    if (this.call(request).kind !== 'done') throw new Error('Invalid session tab acknowledgement');
  }
  private changed(request: Record<string, unknown>): boolean {
    const reply = this.call(request);
    if (reply.kind !== 'changed') throw new Error('Invalid session tab change');
    return boolean(reply.value);
  }
  get name(): string { return textFromUnits(this.read().name); }
  get nameSource(): SessionNameSource {
    const value = this.read().nameSource;
    if (typeof value !== 'string') throw new Error('Invalid session tab name source');
    return value as SessionNameSource;
  }
  rename(name: string): void { this.done({ kind: 'rename', name: units(name) }); }
  renameIfChanged(name: string): boolean { return this.changed({ kind: 'renameIfChanged', name: units(name) }); }
  autoNameTitle(title: string, maxUnits: number): boolean {
    return this.changed({ kind: 'autoNameTitle', title: units(title), maxUnits: maxUnits >>> 0 });
  }
  get color(): SessionColor {
    const value = this.read().color;
    if (value !== 'default' && value !== 'red' && value !== 'orange' && value !== 'yellow' && value !== 'green' && value !== 'blue' && value !== 'purple' && value !== 'pink')
      throw new Error('Invalid session tab color');
    return value;
  }
  setColor(color: string): boolean { return this.changed({ kind: 'setColor', color }); }
  get pinnedAt(): number | null { const value = this.read().pinnedAt; return value === null ? null : numberFromWire(value); }
  setPin(pinned: boolean, at: number): void { this.done({ kind: 'setPin', pinned, at: scalar(at) }); }
  get imageWatcher(): boolean { return boolean(this.read().imageWatcher); }
  set imageWatcher(enabled: boolean) { this.done({ kind: 'setImageWatcher', enabled }); }
  get flickerFilter(): boolean { return boolean(this.read().flickerFilter); }
  set flickerFilter(enabled: boolean) { this.done({ kind: 'setFlickerFilter', enabled }); }
}
