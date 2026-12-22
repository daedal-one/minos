import test from 'node:test';
import assert from 'node:assert/strict';

import { MinosdRpcClient } from '../src/core/rpc-client.js';

test('bootstrap code is redeemed once, scrubbed from the URL, and used to authenticate', async () => {
  const code = 'ab'.repeat(32);
  const requests = [];
  const frames = [];
  const scrubbed = [];
  globalThis.window = {
    history: { replaceState: (_state, _title, url) => scrubbed.push(url) },
  };

  class MockWebSocket {
    constructor(url) {
      this.url = url;
      this.readyState = 1;
      queueMicrotask(() => this.onopen());
    }
    send(raw) {
      const req = JSON.parse(raw);
      frames.push(req);
      const result = req.method === 'minosd.state.get' ? { bubbles: [] } : {};
      queueMicrotask(() =>
        this.onmessage({ data: JSON.stringify({ jsonrpc: '2.0', id: req.id, result }) })
      );
    }
    close() {}
  }

  const client = new MinosdRpcClient({
    autoReconnect: false,
    WebSocketImpl: MockWebSocket,
    fetchImpl: async (url, init) => {
      requests.push({ url, body: init?.body });
      return { ok: true, json: async () => ({ token: 'session-token' }) };
    },
    locationObj: {
      protocol: 'http:',
      host: '127.0.0.1:4319',
      pathname: '/',
      search: '',
      hash: `#bootstrap=${code}`,
    },
  });
  await client.connect();

  assert.deepEqual(scrubbed, ['/']);
  assert.equal(requests[0].url, 'http://127.0.0.1:4319/api/session');
  assert.deepEqual(JSON.parse(requests[0].body), { code });
  assert.equal(frames[0].method, 'minosd.auth');
  assert.equal(frames[0].params.token, 'session-token');
  assert.equal(frames[1].method, 'minosd.subscribe');
  assert.ok(!client.wsUrl.includes('session-token'));
  delete globalThis.window;
});
