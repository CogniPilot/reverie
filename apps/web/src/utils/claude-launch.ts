import { nativeOffice } from '../owner-auth/native-module.js';

export interface ClaudeResumeCommand { id: string; command: string; }

export function renderClaudeLaunch(resumes: readonly ClaudeResumeCommand[], fresh: string): string {
  return nativeOffice().officeClaudeLaunchPlan(JSON.stringify({ resumes, fresh }));
}
