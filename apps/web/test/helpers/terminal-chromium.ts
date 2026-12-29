import type { LaunchOptions } from 'playwright';

/** Each suite imports the driver directly so the browser exclusion check sees it. */
export function terminalChromiumOptions(): LaunchOptions {
  return {
    headless: true,
    chromiumSandbox: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || undefined,
  };
}
