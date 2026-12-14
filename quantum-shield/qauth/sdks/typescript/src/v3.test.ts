import { describe, it, expect } from 'vitest';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { NativeClient } from './v3';

const OK = `while read line; do echo '{"ok":true,"value":{"key_id":"ab"}}'; done`;

function engine(body: string): string {
  const path = join(mkdtempSync(join(tmpdir(), 'qauth-ts-')), 'fake-engine');
  writeFileSync(path, `#!/bin/sh\n${body}\n`, { mode: 0o700 });
  return path;
}

const posix = process.platform !== 'win32';

describe.runIf(posix)('NativeClient contract (fake engines)', () => {
  it('round-trips and refuses use after close', async () => {
    const client = new NativeClient(engine(OK));
    expect(await client.call('public_keys')).toEqual({ key_id: 'ab' });
    expect(await client.call('public_keys')).toEqual({ key_id: 'ab' });
    client.close();
    await expect(client.call('public_keys')).rejects.toThrow('closed');
  });

  it('refuses relative paths and the reserved op field', async () => {
    expect(() => new NativeClient('fake-engine')).toThrow('absolute');
    const client = new NativeClient(engine(OK));
    await expect(client.call('x', { op: 'y' })).rejects.toThrow('reserved');
    client.close();
  });

  it.each([
    "read line; echo 'not json'",
    'read line; exit 0',
    "read line; head -c 300000 /dev/zero | tr '\\0' 'a'; echo",
  ])('kills the client on a malformed response: %s', async (body) => {
    const client = new NativeClient(engine(body));
    await expect(client.call('public_keys')).rejects.toThrow('unavailable');
    await expect(client.call('public_keys')).rejects.toThrow('closed');
  });

  it.each(['{"ok":false,"error":"invalid_request"}', '{"ok":true,"value":[1]}', '{"ok":true}'])(
    'treats %s as a rejection',
    async (line) => {
      const client = new NativeClient(engine(`while read l; do echo '${line}'; done`));
      await expect(client.call('public_keys')).rejects.toThrow('rejected');
      client.close();
    }
  );

  it('enforces the per-call deadline', async () => {
    const client = new NativeClient(engine('read line; sleep 30'), { timeoutMs: 500 });
    const started = Date.now();
    await expect(client.call('public_keys')).rejects.toThrow('unavailable');
    expect(Date.now() - started).toBeLessThan(5000);
  });

  it('pins the engine digest and reads the environment', async () => {
    const path = engine(OK);
    const good = createHash('sha256').update(readFileSync(path)).digest('hex');
    new NativeClient(path, { expectedSha256: good }).close();
    expect(() => new NativeClient(path, { expectedSha256: '0'.repeat(64) })).toThrow(
      'digest mismatch'
    );
    expect(() => new NativeClient(path, { expectedSha256: 'xyz' })).toThrow('64 hex');
    process.env.QAUTH_NATIVE_ENGINE = path;
    process.env.QAUTH_NATIVE_ENGINE_SHA256 = '1'.repeat(64);
    expect(() => NativeClient.fromEnv()).toThrow('digest mismatch');
    process.env.QAUTH_NATIVE_ENGINE_SHA256 = good;
    NativeClient.fromEnv().close();
    delete process.env.QAUTH_NATIVE_ENGINE;
    delete process.env.QAUTH_NATIVE_ENGINE_SHA256;
    const body =
      'read line; echo "{\\"ok\\":true,\\"value\\":{\\"v\\":\\"$QAUTH_CLIENT_PROFILE\\"}}"';
    const client = new NativeClient(engine(body), {
      env: { ...process.env, QAUTH_CLIENT_PROFILE: 'phone-7' },
    });
    expect(await client.call('public_keys')).toEqual({ v: 'phone-7' });
    client.close();
  });
});
