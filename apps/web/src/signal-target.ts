import { nativeOffice } from './owner-auth/native-module.js';

export type PaneLiveness =
  | { state: 'live'; pid: number }
  | { state: 'dead' | 'missing' | 'ambiguous' | 'unreadable' };

export function parseLivePane(output: string | null, muxName: string): PaneLiveness {
  return nativeOffice().officeReadPaneLiveness(output, muxName);
}
