import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";

import { handleFetch, handleScheduled, type D1Database, type Env } from "../src/index.ts";

type StoredRow = Record<string, unknown>;

class FakeStatement {
  private readonly db: FakeD1;
  private readonly sql: string;
  private params: unknown[] = [];

  constructor(db: FakeD1, sql: string) {
    this.db = db;
    this.sql = sql;
  }

  bind(...params: unknown[]): FakeStatement {
    this.params = params;
    return this;
  }

  async first(): Promise<unknown | null> {
    if (/^SELECT 1 AS found FROM crash WHERE report_id = \?/i.test(this.sql.trim())) {
      const reportId = this.params[0];
      return this.db.rows.some((row) => row.report_id === reportId) ? { found: 1 } : null;
    }
    throw new Error(`unexpected first query: ${this.sql}`);
  }

  async run(): Promise<{ success: boolean }> {
    if (/^INSERT INTO crash/i.test(this.sql.trim())) {
      const [report_id, app_version, os_build, arch, error_code, stack] = this.params;
      if (this.db.rows.some((row) => row.report_id === report_id)) {
        throw new Error("UNIQUE constraint failed: crash.report_id");
      }
      this.db.rows.push({ report_id, app_version, os_build, arch, error_code, stack });
      return { success: true };
    }
    if (/^DELETE FROM crash WHERE received_at/i.test(this.sql.trim())) {
      this.db.cleanupParams.push(this.params);
      return { success: true };
    }
    throw new Error(`unexpected run query: ${this.sql}`);
  }
}

class FakeD1 implements D1Database {
  rows: StoredRow[] = [];
  cleanupParams: unknown[][] = [];

  prepare(sql: string) {
    return new FakeStatement(this, sql);
  }
}

function envWith(db: FakeD1): Env {
  return { DB: db };
}

function validReport() {
  return {
    app_version: "0.2.4",
    os_build: "Windows 11 23H2 build 22631",
    arch: "x86_64",
    error_code: "brain_start_failed",
    stack: "at start (brain.ts:10:4)",
    report_id: randomUUID(),
  };
}

function crashRequest(body: unknown, headers: Record<string, string> = {}): Request {
  return new Request("https://crash.heffy.dev/v1/crash", {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
}

test("valid report is accepted and stored without the client IP", async () => {
  const db = new FakeD1();
  const report = validReport();
  const response = await handleFetch(
    crashRequest(report, { "cf-connecting-ip": "203.0.113.9" }),
    envWith(db),
  );

  assert.equal(response.status, 202);
  assert.equal(db.rows.length, 1);
  assert.deepEqual(db.rows[0], report);
  assert.equal("ip" in db.rows[0], false);
  assert.equal(JSON.stringify(db.rows[0]).includes("203.0.113.9"), false);
});

test("unknown field returns 400", async () => {
  const db = new FakeD1();
  const response = await handleFetch(
    crashRequest({ ...validReport(), screen_text: "secret" }),
    envWith(db),
  );

  assert.equal(response.status, 400);
  assert.equal(db.rows.length, 0);
});

test("wrong content type returns 415", async () => {
  const db = new FakeD1();
  const response = await handleFetch(
    crashRequest(validReport(), { "content-type": "text/plain" }),
    envWith(db),
  );

  assert.equal(response.status, 415);
  assert.equal(db.rows.length, 0);
});

test("body over 64 KB returns 413", async () => {
  const db = new FakeD1();
  const report = validReport();
  report.stack = "a".repeat(65 * 1024);
  const body = JSON.stringify(report);
  assert.ok(Buffer.byteLength(body, "utf8") > 64 * 1024);
  const response = await handleFetch(crashRequest(report), envWith(db));

  assert.equal(response.status, 413);
  assert.equal(db.rows.length, 0);
});

test("oversized streamed body returns 413 and stops reading early", async () => {
  const db = new FakeD1();
  let pulls = 0;
  let cancelled = false;
  const chunk = new Uint8Array(32 * 1024).fill(0x20);
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (pulls >= 5) {
        controller.close();
        return;
      }
      pulls += 1;
      controller.enqueue(chunk);
    },
    cancel() {
      cancelled = true;
    },
  });
  const init = {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: stream,
    duplex: "half",
  } as RequestInit;
  const request = new Request("https://crash.heffy.dev/v1/crash", init);

  assert.equal(request.headers.get("content-length"), null);
  const response = await handleFetch(request, envWith(db));

  assert.equal(response.status, 413);
  assert.equal(db.rows.length, 0);
  assert.equal(pulls, 3);
  assert.equal(cancelled, true);
});

test("same report_id is rate limited", async () => {
  const db = new FakeD1();
  const report = validReport();
  const first = await handleFetch(crashRequest(report), envWith(db));
  const second = await handleFetch(crashRequest(report), envWith(db));

  assert.equal(first.status, 202);
  assert.equal(second.status, 429);
  assert.equal(db.rows.length, 1);
});

test("scheduled cleanup removes rows older than 90 days", async () => {
  const db = new FakeD1();
  await handleScheduled(envWith(db));

  assert.deepEqual(db.cleanupParams, [["-90 days"]]);
});
