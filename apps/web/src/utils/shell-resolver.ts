import { nativeOffice } from '../owner-auth/native-module.js';

export function resolveLocalShell(): string {
  return nativeOffice().officeResolveLocalShell(process.env.SHELL);
}

export function loginShellArgs(path: string): string {
  return nativeOffice().officeShellLoginArgs(path).map(flag => ` ${flag}`).join('');
}
