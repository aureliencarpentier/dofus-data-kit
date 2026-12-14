#!/usr/bin/env node
'use strict';

const { spawn } = require('node:child_process');
const { constants } = require('node:os');

const platform = `${process.platform}-${process.arch}`;
const supported = new Set(['darwin-arm64', 'darwin-x64', 'win32-x64', 'linux-x64', 'linux-arm64']);
const args = process.argv.slice(2);
const json = args.slice(0, args.includes('--') ? args.indexOf('--') : args.length).includes('--json');
const packageName = `dofusdb-fetcher-${platform}`;
const executable = process.platform === 'win32' ? 'dofusdb.exe' : 'dofusdb';

function fail(message) {
  if (json) process.stdout.write(JSON.stringify({ error: message, exit_code: 1 }) + '\n');
  else process.stderr.write(`Error: ${message}\n`);
  process.exitCode = 1;
}

function launch() {
  if (!supported.has(platform)) {
    fail(`No prebuilt dofusdb binary for ${platform}. See the distribution guide.`);
    return;
  }
  let path;
  try {
    path = require.resolve(`${packageName}/bin/${executable}`);
  } catch {
    fail(`Missing ${packageName}. Install dofusdb-fetcher with optional dependencies enabled.`);
    return;
  }

  const child = spawn(path, args, { stdio: 'inherit' });
  const handlers = new Map();
  for (const signal of ['SIGINT', 'SIGTERM']) {
    const forward = () => {
      // Windows delivers Ctrl+C to both processes in the attached console.
      if (process.platform !== 'win32' || signal !== 'SIGINT') child.kill(signal);
    };
    handlers.set(signal, forward);
    process.on(signal, forward);
  }
  child.once('error', (error) => fail(`Cannot run dofusdb: ${error.message}`));
  child.once('exit', (code, signal) => {
    for (const [name, handler] of handlers) process.removeListener(name, handler);
    process.exitCode = code ?? (128 + (constants.signals[signal] ?? 1));
  });
}

launch();
