/** Experimental client using the same native Rust cryptographic engine. */
import { spawn } from 'node:child_process';
import type { ChildProcessWithoutNullStreams } from 'node:child_process';
import { isAbsolute } from 'node:path';

type Reply = { ok: boolean; value?: Record<string, unknown> };

/** One local process, one ephemeral hybrid keypair. Never log IPC messages. */
export class NativeClient {
  private readonly child: ChildProcessWithoutNullStreams;
  private pending?: {
    resolve: (value: Record<string, unknown>) => void;
    reject: (error: Error) => void;
  };
  private buffer = Buffer.alloc(0);
  private closed = false;
  constructor(executable: string) {
    if (!isAbsolute(executable)) {
      throw new Error('absolute verified executable path required');
    }
    this.child = spawn(executable, [], { shell: false, stdio: ['pipe', 'pipe', 'pipe'] });
    this.child.stderr.resume();
    this.child.on('error', () => this.close());
    this.child.on('exit', () => this.close());
    this.child.stdin.on('error', () => this.close());
    this.child.stdout.on('data', (chunk: Buffer) => {
      if (this.closed) {
        return;
      }
      if (this.buffer.length + chunk.length > 262144) {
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
        pending.reject(new Error('invalid native response'));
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
    if (Buffer.byteLength(data) > 131072) {
      return Promise.reject(new Error('request too large'));
    }
    return new Promise((resolve, reject) => {
      this.pending = { resolve, reject };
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
    this.pending?.reject(new Error('native client unavailable; reauthenticate'));
    this.pending = undefined;
    this.child.kill();
  }
}
