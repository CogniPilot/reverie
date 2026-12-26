import { nativeOffice, type NativePaneDeadline } from '../../src/owner-auth/native-module.js';
import {
  nativeScreenOptions,
  type DecisionAge, type FirstRunScanEnd, type FirstRunScanLimits, type FirstRunScanStep,
  type ProviderScreenReadOptions, type StartupScreenStatus,
} from '../../src/session-first-run-screens.js';

/** Exercise the standalone native scan with historical frames and custom limits. */
export class FirstRunScan {
  private readonly scan: InstanceType<ReturnType<typeof nativeOffice>['OfficeFirstRunScan']>;

  constructor(limits?: FirstRunScanLimits) {
    this.scan = new (nativeOffice().OfficeFirstRunScan)(limits);
  }

  get retryDelayMs(): number {
    return this.scan.retryDelayMs;
  }

  get captureUnits(): number {
    return this.scan.captureUnits;
  }

  arm(now: number): void {
    this.scan.arm(now);
  }

  attached(): void {
    this.scan.attached();
  }

  carried(): boolean {
    return this.scan.carried();
  }

  get shortOfComposer(): boolean {
    return this.scan.shortOfComposer;
  }

  composerSeen(): void {
    this.scan.composerSeen();
  }

  claimShape(screenId: string): boolean {
    return this.scan.claimShape(screenId);
  }

  get active(): boolean {
    return this.scan.active;
  }

  get endReason(): FirstRunScanEnd | null {
    return this.scan.endReason ?? null;
  }

  disarm(): void {
    this.scan.disarm();
  }

  due(now: number): boolean {
    return this.scan.due(now);
  }

  nextRetry(): NativePaneDeadline | undefined {
    return this.scan.nextRetry() ?? undefined;
  }

  claimRead(now: number, inputHeld: boolean, retry?: number): number | undefined {
    return this.scan.claimRead(now, inputHeld, retry) ?? undefined;
  }

  discardRead(claim: number): void {
    this.scan.discardRead(claim);
  }

  answering(screenId: string, now: number): boolean {
    return this.scan.answering(screenId, now);
  }

  read(now: number, text: string, options: ProviderScreenReadOptions = {}): FirstRunScanStep {
    return this.scan.read(now, text, nativeScreenOptions(options));
  }

  readClaimed(claim: number, now: number, text: string, options: ProviderScreenReadOptions): FirstRunScanStep {
    return this.scan.readClaimed(claim, now, text, nativeScreenOptions(options));
  }

  startup(now: number, text: string, options: ProviderScreenReadOptions): StartupScreenStatus | null {
    return this.scan.startup(now, text, nativeScreenOptions(options)) ?? null;
  }

  observeDecision(now: number, scope: string | undefined, text: string | undefined, options: ProviderScreenReadOptions,
    boxedReport?: string): DecisionAge | null {
    return this.scan.observeDecision(now, scope, text, nativeScreenOptions(options), boxedReport) ?? null;
  }

  refund(screenId: string): void {
    this.scan.refund(screenId);
  }

  claimKey(claim: number): boolean {
    return this.scan.claimKey(claim);
  }

  keyCurrent(claim: number): boolean {
    return this.scan.keyCurrent(claim);
  }

  settleKey(claim: number, confirmedRefused: boolean): void {
    this.scan.settleKey(claim, confirmedRefused);
  }
}
