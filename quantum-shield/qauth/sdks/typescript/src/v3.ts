/** Experimental client using the same native Rust cryptographic engine. */
import { spawn } from 'node:child_process';
import type { ChildProcessWithoutNullStreams } from 'node:child_process';
import { createHash, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { isAbsolute } from 'node:path';

type Reply = { ok: boolean; value?: Record<string, unknown> };

const MAX_REQUEST = 131072;
const MAX_RESPONSE = 262144;

/** Options for a NativeClient. */
export interface NativeClientOptions {
  /** Pin the engine binary: 64 hex characters, checked before it starts. */
  expectedSha256?: string;
  /** Per-call deadline in milliseconds (default 10000, at most 300000). */
  timeoutMs?: number;
  /** Engine environment (e.g. a persistent identity configuration). */
  env?: NodeJS.ProcessEnv;
}

/**
 * One trusted engine process (qauth-client-v3). Its identity is ephemeral
 * unless the environment configures a sealed persistent identity. A call
 * that misses its deadline kills the engine; the client is then unusable.
 * Never log IPC messages: they contain secrets.
 */
export class NativeClient {
  private readonly child: ChildProcessWithoutNullStreams;
  private readonly timeoutMs: number;
  private pending?: {
    resolve: (value: Record<string, unknown>) => void;
    reject: (error: Error) => void;
    timer: NodeJS.Timeout;
  };
  private buffer = Buffer.alloc(0);
  private closed = false;

  /** Engine path from QAUTH_NATIVE_ENGINE, digest pin from QAUTH_NATIVE_ENGINE_SHA256. */
  static fromEnv(options: Omit<NativeClientOptions, 'expectedSha256'> = {}): NativeClient {
    const digest = process.env.QAUTH_NATIVE_ENGINE_SHA256;
    return new NativeClient(process.env.QAUTH_NATIVE_ENGINE ?? '', {
      ...options,
      expectedSha256: digest !== undefined && digest !== '' ? digest : undefined,
    });
  }

  constructor(executable: string, options: NativeClientOptions = {}) {
    if (!isAbsolute(executable)) {
      throw new Error('absolute verified executable path required');
    }
    this.timeoutMs = options.timeoutMs ?? 10000;
    if (!(this.timeoutMs > 0 && this.timeoutMs <= 300000)) {
      throw new Error('timeoutMs must be between 0 and 300000');
    }
    if (options.expectedSha256 !== undefined) {
      const expected = options.expectedSha256.toLowerCase();
      if (!/^[0-9a-f]{64}$/.test(expected)) {
        throw new Error('expectedSha256 must be 64 hex characters');
      }
      const actual = createHash('sha256').update(readFileSync(executable)).digest('hex');
      if (!timingSafeEqual(Buffer.from(actual), Buffer.from(expected))) {
        throw new Error('native engine digest mismatch');
      }
    }
    this.child = spawn(executable, [], {
      shell: false,
      stdio: ['pipe', 'pipe', 'pipe'],
      env: options.env,
      // Own process group on POSIX so a kill also reaps any children.
      detached: process.platform !== 'win32',
    });
    this.child.stderr.resume();
    this.child.on('error', () => this.close());
    this.child.on('exit', () => this.close());
    this.child.stdin.on('error', () => this.close());
    this.child.stdout.on('data', (chunk: Buffer) => {
      if (this.closed) {
        return;
      }
      if (this.buffer.length + chunk.length > MAX_RESPONSE) {
        this.close();
        return;
      }
      this.buffer = Buffer.concat([this.buffer, chunk]);
      const end = this.buffer.indexOf(10);
      if (end < 0) {
        return;
      }
      if (!this.pending || end + 1 !== this.buffer.length) {
        this.close();
        return;
      }
      const pending = this.pending;
      this.pending = undefined;
      clearTimeout(pending.timer);
      try {
        const result = JSON.parse(this.buffer.subarray(0, end).toString('utf8')) as Reply;
        this.buffer.fill(0);
        this.buffer = Buffer.alloc(0);
        if (
          result.ok === true &&
          result.value &&
          typeof result.value === 'object' &&
          !Array.isArray(result.value)
        ) {
          pending.resolve(result.value);
        } else {
          pending.reject(new Error('QAuth request rejected'));
        }
      } catch {
        pending.reject(new Error('native client unavailable; reauthenticate'));
        this.close();
      }
    });
  }

  call(operation: string, fields: Record<string, unknown> = {}): Promise<Record<string, unknown>> {
    if (this.closed || this.pending) {
      return Promise.reject(new Error('native client closed or busy'));
    }
    if (Object.prototype.hasOwnProperty.call(fields, 'op')) {
      return Promise.reject(new Error('reserved operation field'));
    }
    let data: string;
    try {
      data = JSON.stringify({ op: operation, ...fields }) + '\n';
    } catch {
      return Promise.reject(new Error('invalid request'));
    }
    if (Buffer.byteLength(data) > MAX_REQUEST) {
      return Promise.reject(new Error('request too large'));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => this.close(), this.timeoutMs);
      this.pending = { resolve, reject, timer };
      this.child.stdin.write(data, (err) => {
        if (err) {
          this.close();
        }
      });
    });
  }

  close(): void {
    if (this.closed) {
      return;
    }
    this.closed = true;
    this.buffer.fill(0);
    this.buffer = Buffer.alloc(0);
    if (this.pending) {
      clearTimeout(this.pending.timer);
      this.pending.reject(new Error('native client unavailable; reauthenticate'));
      this.pending = undefined;
    }
    const pid = this.child.pid;
    if (pid !== undefined && process.platform !== 'win32') {
      try {
        process.kill(-pid, 'SIGKILL');
      } catch {
        // Group already gone.
      }
    }
    this.child.kill('SIGKILL');
  }
}
