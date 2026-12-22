/** Paired-office adapter for native capsule observations and readback data. */
import { nativeOffice } from './owner-auth/native-module.js';
export { WORKER_CLIENT_ENTRY, WORKER_CLIENT_PREFIX } from './worker-client-paths.js';

interface ClientReadback {
  version: 1;
  purpose: 'reverie-worker-client-readback-v1';
  manifestDigest: string;
  entrySha256: string;
  filesChecked: number;
  nodeMajor: number;
  ownerUid: number;
}

interface CredentialReadback {
  version: 1;
  purpose: 'reverie-worker-credential-readback-v1';
  manifestDigest: string;
  sessionId: string;
  tokenDigest: string;
}

export function inspectWorkerClientFiles(root: string, expectedDigest: string): ClientReadback {
  return JSON.parse(nativeOffice().officeInspectWorkerClient(root, expectedDigest, Number(process.versions.node.split('.')[0])));
}

export function parseWorkerClientReadback(raw: string, expectedDigest: string): ClientReadback {
  return JSON.parse(nativeOffice().officeParseWorkerClient(raw, expectedDigest));
}

export function parseWorkerCredentialReadback(raw: string, expectedDigest: string, expectedSID: string): CredentialReadback {
  return JSON.parse(nativeOffice().officeParseWorkerClientCredential(raw, expectedDigest, expectedSID));
}
