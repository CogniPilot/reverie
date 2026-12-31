import { nativeOffice } from '../../src/owner-auth/native-module.js';

/** Construct a local terminal with a real native identity and runtime. */
export function sessionTerminalFixture(useMux = false) {
  const office = nativeOffice();
  const identity = new office.OfficeSessionIdentity({
    id: 'fixture', remote: false, workerAttachOnly: false, historyLimit: 100, createdAt: 1,
  });
  const runtime = new office.OfficeSessionRuntime('shell', false);
  const { terminal, hooks } = office.officeCreateSessionControls({
    useMux,
    docker: false, remote: false, resourceLaunch: false, remoteViewer: false,
    discovered: false, dockerContinuation: false, restoredHold: false,
  }, identity.source(), runtime);
  return { terminal, identity, runtime, hooks };
}
