import assert from 'node:assert/strict';
import { test } from 'node:test';
import { EventEmitter } from 'node:events';
import childProcess from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import extension from '../config/pi/extensions/vega.ts';

function handlers() {
  const events = {};
  extension({ on(name, fn) { events[name] = fn; } });
  return events;
}
const ctx = { cwd: '/scratch/project', sessionManager: { getSessionId: () => 'pi-session' } };

test('Pi lifecycle uses the actual mux stdin contract in a scratch HOME', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'vega-pi-hooks-'));
  const oldHome = process.env.HOME;
  const oldPath = process.env.PATH;
  try {
    process.env.HOME = dir;
    process.env.PATH = `${dir}:${oldPath}`;
    writeFileSync(join(dir, 'vega-mux'), '#!/bin/sh\necho "$*" >> "$HOME/args"\ncat >> "$HOME/payload"\necho >> "$HOME/payload"\n', { mode: 0o755 });
    const h = handlers();
    assert.deepEqual(Object.keys(h), ['session_start', 'agent_start', 'agent_end', 'agent_settled', 'session_shutdown']);
    await h.session_start({ reason: 'resume' }, ctx);
    await h.agent_start({}, ctx);
    await h.agent_end({ messages: [
      { role: 'assistant', content: [{ type: 'text', text: 'old?' }] },
      { role: 'assistant', content: [{ type: 'thinking', thinking: 'private' }, { type: 'text', text: 'Ready?' }] },
      { role: 'toolResult', content: [{ type: 'text', text: 'ignore' }] },
    ] }, ctx);
    assert.equal(readFileSync(join(dir, 'args'), 'utf8').trim().split('\n').length, 2, 'agent_end is not idle yet');
    await h.agent_settled({}, ctx);
    await h.session_shutdown({}, ctx);
    const payloads = readFileSync(join(dir, 'payload'), 'utf8').trim().split('\n').map(JSON.parse);
    assert.deepEqual(payloads.map(p => p.hook_event_name), ['SessionStart', 'UserPromptSubmit', 'Stop', 'SessionEnd']);
    assert.ok(payloads.every(p => p.session_id === 'pi-session' && p.cwd === ctx.cwd));
    assert.equal(payloads[0].source, 'resume');
    assert.equal(payloads[2].last_assistant_message, 'Ready?');
    assert.equal(readFileSync(join(dir, 'args'), 'utf8'), 'hook state\nhook state\nhook state\nhook state\n');
    await h.session_start({ reason: 'new' }, ctx);
    await h.agent_settled({}, ctx);
    assert.equal(JSON.parse(readFileSync(join(dir, 'payload'), 'utf8').trim().split('\n').at(-1)).last_assistant_message, '');
  } finally {
    process.env.HOME = oldHome;
    process.env.PATH = oldPath;
    rmSync(dir, { recursive: true, force: true });
  }
});

test('Pi telemetry fails open on missing helpers and metadata', async () => {
  const oldPath = process.env.PATH;
  try {
    process.env.PATH = '/nonexistent-vega-pi-test';
    await handlers().agent_start({}, ctx);
    await handlers().agent_start({}, { sessionManager: { getSessionId() { throw Error('unavailable'); } } });
  } finally { process.env.PATH = oldPath; }
});

test('Pi helper has a five second SIGKILL deadline even if close never arrives', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const child = new EventEmitter();
  child.stdin = new EventEmitter();
  child.stdin.end = () => {};
  child.stdin.destroy = () => {};
  let killed;
  child.kill = signal => { killed = signal; };
  t.mock.method(childProcess, 'spawn', (bin, args, options) => {
    assert.equal(bin, 'vega-mux');
    assert.deepEqual(args, ['hook', 'state']);
    assert.equal(options.timeout, 5000);
    assert.equal(options.killSignal, 'SIGKILL');
    return child;
  });
  syncBuiltinESMExports();
  try {
    let completed = false;
    const pending = handlers().agent_start({}, ctx).then(() => { completed = true; });
    t.mock.timers.tick(4999);
    await Promise.resolve();
    assert.equal(completed, false);
    t.mock.timers.tick(1);
    await pending;
    assert.equal(killed, 'SIGKILL');
    child.emit('error', Error('late error'));
  } finally {
    t.mock.restoreAll();
    syncBuiltinESMExports();
  }
});

test('Pi telemetry fails open on synchronous spawn throws and helper failures', async (t) => {
  t.mock.method(childProcess, 'spawn', () => { throw Error('Bun posix_spawn failure'); });
  syncBuiltinESMExports();
  try {
    await handlers().agent_start({}, ctx);
    t.mock.restoreAll();
    for (const outcome of ['error', 'close']) {
      t.mock.method(childProcess, 'spawn', () => {
        const child = new EventEmitter();
        child.stdin = new EventEmitter();
        child.stdin.end = () => queueMicrotask(() => child.emit(outcome, outcome === 'error' ? Error('failed') : 1));
        return child;
      });
      syncBuiltinESMExports();
      await handlers().agent_start({}, ctx);
      t.mock.restoreAll();
    }
  } finally {
    t.mock.restoreAll();
    syncBuiltinESMExports();
  }
});
