import { describe, expect, it, vi } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { parseDockerPlanProtocol, requireDockerPlanProtocol } from '../src/docker-plan-protocol.js';
describe('exact native plan protocol compatibility', () => {
  const fields = nativeOffice().officePlanReceiptFields(),
    value = { version: 1, purpose: 'reverie-plan-protocol-v1', protocol: 2, receiptFields: fields };
  it('requires the entire current19-field receipt contract', () => {
    expect(fields).toHaveLength(19);
    expect(() => parseDockerPlanProtocol(JSON.stringify(value) + '\n')).not.toThrow();
  });
  it.each(['old', 'missing', 'duplicate', 'unknown', 'extra', 'oversize'] as const)(
    'refuses %s ABI before source-stop authority',
    (change) => {
      const input = structuredClone(value);
      if (change === 'old') input.protocol = 1;
      if (change === 'missing') input.receiptFields.pop();
      if (change === 'duplicate') input.receiptFields[1] = input.receiptFields[0]!;
      if (change === 'unknown') input.receiptFields[1] = 'unknownReceipt';
      if (change === 'extra') Object.assign(input, { capable: true });
      const text = change === 'oversize' ? ' '.repeat(8193) : JSON.stringify(input);
      expect(() => parseDockerPlanProtocol(text)).toThrow('unavailable');
    }
  );
});

it('rechecks move authority after the asynchronous installed worker probe', async () => {
  const office = nativeOffice();
  const original = office.officeVerifyInstalledPlanProtocol;
  let complete!: (value: boolean) => void;
  const probe = vi.fn(() => new Promise<boolean>(resolve => { complete = resolve; }));
  office.officeVerifyInstalledPlanProtocol = probe;
  try {
    const current = vi.fn().mockImplementationOnce(() => {}).mockImplementation(() => {
      throw new Error('The plan move authorization changed');
    });
    const move = requireDockerPlanProtocol('a'.repeat(64), current);
    expect(probe).toHaveBeenCalledWith('a'.repeat(64));
    expect(current).toHaveBeenCalledOnce();
    complete(true);
    await expect(move).rejects.toThrow('The plan move authorization changed');
    expect(current).toHaveBeenCalledTimes(2);
  } finally {
    office.officeVerifyInstalledPlanProtocol = original;
  }
});
