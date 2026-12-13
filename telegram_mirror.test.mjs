import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { publishMirror } from './telegram_mirror.mjs';

const hostBuild = 'a'.repeat(40);
const load = name => Buffer.from(name);
const engines = ['extera', 'inugram'].map(id => {
  const asset = id + '-1.0.0-arm64-v8a.egengine';
  return { id, asset, hostBuild, size: load(asset).length, sha256: createHash('sha256').update(load(asset)).digest('hex') };
});
const catalog = Buffer.from(JSON.stringify({ engines }) + '\n');

test('publish index only after both documents, mapping by name and preserving signed bytes', async () => {
  const calls = [];
  await publishMirror(catalog, 'YWJj', load, async (method, body) => {
    calls.push(method);
    assert.equal(body.get('chat_id'), '@entinyGramStorage');
    if (method === 'sendMediaGroup') {
      return engines.map(({ id, asset, size }, i) => {
        assert.equal(body.get(id).name, asset);
        return { message_id: 8 + i, document: { file_name: asset, file_size: size } };
      });
    }
    const lines = body.get('text').split('\n');
    assert.deepEqual(lines, ['#eg' + hostBuild, catalog.toString('base64'), 'YWJj', '9', '8']);
  });
  assert.deepEqual(calls, ['sendMediaGroup', 'sendMessage']);
});

test('do not advertise incomplete uploads', async () => {
  const calls = [];
  await assert.rejects(publishMirror(catalog, 'YWJj', load, async method => {
    calls.push(method);
    return [];
  }), /Missing Telegram document/);
  assert.deepEqual(calls, ['sendMediaGroup']);
});

test('reject altered engines before uploading', async () => {
  await assert.rejects(publishMirror(catalog, 'YWJj', () => Buffer.alloc(1), assert.fail), /differs/);
});
