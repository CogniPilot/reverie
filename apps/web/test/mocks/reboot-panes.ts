import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { stockProtocolWire, type RebootRegistration } from '../../src/reboot-restore.js';

export function livePanes(...panes: RebootRegistration[]) {
  const store = new (nativeOffice().OfficeStateSessions)();
  return store.captureRebootPanes(panes).observe(stockProtocolWire);
}
