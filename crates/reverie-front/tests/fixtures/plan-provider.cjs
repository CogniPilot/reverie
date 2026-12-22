// A stand-in for the Claude and Codex clients' sign-in commands. The Office runs it in the
// sign-in pane: it prints the provider's prompt, takes a pasted code, and finishes when the test
// places `complete` or `reject` in the login directory.
const fs = require('node:fs');
const path = require('node:path');
const input = require('node:readline');
const command = process.argv.slice(2).join(' ');
if (command === '--version') process.exit(0);
const claude = command.startsWith('auth ');
const dir = claude ? process.env.CLAUDE_CONFIG_DIR : process.env.CODEX_HOME;
const file = (name) => path.join(dir, name);
const credential = file(claude ? '.credentials.json' : 'auth.json');
if (command.includes('status')) {
  const loggedIn = fs.existsSync(credential);
  if (claude) {
    console.log(JSON.stringify({ loggedIn, email: 'fixture@example.invalid', authMethod: 'claude.ai', apiProvider: 'firstParty' }));
  } else if (loggedIn) {
    console.log('Logged in using ChatGPT');
  }
  process.exit(loggedIn ? 0 : 1);
}
if (claude) {
  console.log('If the browser did not open, visit: https://claude.com/cai/oauth/authorize?code=true&state=fixture');
  console.log('Paste code here if prompted >');
  input.createInterface({ input: process.stdin }).on('line', (value) => fs.writeFileSync(file('submitted'), value));
} else {
  console.log('https://auth.openai.com/codex/device');
  console.log('XE1C-NRJKZ');
}
setInterval(() => {
  if (fs.existsSync(file('reject'))) {
    console.log('OAuth error: Invalid code');
    process.exit(1);
  }
  if (fs.existsSync(file('complete'))) {
    fs.writeFileSync(credential, '{}');
    process.exit(0);
  }
}, 20);
