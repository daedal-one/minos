import test from 'node:test';
import assert from 'node:assert/strict';

import { MinosdRpcClient } from '../src/core/rpc-client.js';

const httpClient = (fetchImpl) => {
  const client = new MinosdRpcClient({
    wsUrl: 'ws://127.0.0.1:4319/ws',
    httpBaseUrl: 'http://127.0.0.1:4319',
    autoReconnect: false,
    WebSocketImpl: null,
    fetchImpl,
  });
  client.mode = 'http';
  return client;
};
const approve = ['minosd.uxp.action', { action: 'consent_approve', id: 'x' }];

test('an error from the daemon is reported and does not switch to the simulator', async () => {
  const client = httpClient(async () => ({
    ok: true,
    json: async () => ({ error: { code: -32010, message: 'uxp-agent unavailable' } }),
  }));
  await assert.rejects(client.call(...approve), /uxp-agent unavailable/);
  assert.equal(client.getMode(), 'http');
});

test('security controls never succeed without the daemon', async () => {
  const client = httpClient(async () => {
    throw new TypeError('fetch failed');
  });
  await assert.rejects(client.call(...approve));
  assert.equal(client.getMode(), 'offline');
  await assert.rejects(client.call('minosd.uxp.status', {}));
  await assert.rejects(client.call('minosd.uxp.action', { action: 'panic_revoke' }));
  await assert.rejects(client.call('minosd.lease.panic_revoke', {}));
  // The rest of the shell still falls back.
  const res = await client.call('minosd.room.switch', { room_id: 'personale' });
  assert.equal(res.active_room_id, 'personale');
});

test('the demo still simulates them, without claiming hardware trust', async () => {
  const client = new MinosdRpcClient({ forceOffline: true, autoReconnect: false });
  const status = await client.call('minosd.uxp.status', {});
  assert.equal(status.connected, true);
  assert.equal(status.hardware_trust, null);
});
