import { chromium } from 'playwright';

/** Use the supplied browser for both CI and the native development shell. */
export function launchTerminalBrowser() {
  return chromium.launch({
    headless: true,
    chromiumSandbox: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || undefined,
  });
}
