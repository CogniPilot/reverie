/** Run-summary codec over the shared complete-document transport. */
import { documentCall, documentField, documentHandle } from './document-transfer.js';
export { units } from './document-transfer.js';
export { scalar } from './wire-number.js';
export function summaryCall(request: unknown): unknown { return documentCall('runSummaries', request); }
export function summaryField(request: unknown, key: string): unknown { return documentField('runSummaries', request, key); }
export function summaryComplete(request: unknown): void {
  documentCall('runSummaries', request, (reply) => {
    if (reply !== 'complete') throw new Error('Invalid run-summary completion');
  });
}
export function summaryHandle(value: unknown): number { return documentHandle(value); }
