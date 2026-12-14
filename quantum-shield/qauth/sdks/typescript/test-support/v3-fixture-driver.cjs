#!/usr/bin/env node
// Local test driver only. Proxies JSONL through the compiled TypeScript SDK.
'use strict';
const { NativeClient } = require('../dist/index.js');
const readline = require('node:readline');

async function main() {
  const client = new NativeClient(process.env.QAUTH_NATIVE_ENGINE || '');
  const input = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  try {
    for await (const line of input) {
      if (Buffer.byteLength(line) > 131071) break;
      try {
        const parsed = JSON.parse(line);
        if (typeof parsed?.op !== 'string') throw new Error('invalid');
        const { op, ...fields } = parsed;
        const value = await client.call(op, fields);
        process.stdout.write(JSON.stringify({ ok: true, value }) + '\n');
      } catch {
        process.stdout.write('{"ok":false,"error":"invalid_request"}\n');
      }
    }
  } finally { client.close(); }
}
main().catch(() => { process.exitCode = 1; });
