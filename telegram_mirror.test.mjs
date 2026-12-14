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

test('publish compatible and dual indexes only after both arm pairs arrive', async () => {
  const rows = ['arm64-v8a', 'armeabi-v7a'].flatMap((abi, i) => engines.map(e => {
    const asset = e.asset.replace('arm64-v8a', abi);
    return { ...e, abi, hostBuild: i ? 'b'.repeat(40) : hostBuild, asset, size: load(asset).length,
      sha256: createHash('sha256').update(load(asset)).digest('hex') };
  }));
  const signed = Buffer.from(JSON.stringify({ engines: rows }));
  const posts = [];
  let id = 10;
  await publishMirror(signed, 'YWJj', load, async (method, body) => {
    if (method === 'sendMediaGroup') return ['extera', 'inugram'].map(key => ({
      message_id: ++id, document: { file_name: body.get(key).name, file_size: body.get(key).size },
    }));
    assert.equal(id, 14);
    posts.push(body.get('text').split('\n'));
  });
  assert.deepEqual(posts[0], ['#eg' + hostBuild, signed.toString('base64'), 'YWJj', '12', '11']);
  assert.deepEqual(posts[1], [...posts[0], '14', '13']);
  rows[3].sha256 = '0'.repeat(64);
  await assert.rejects(publishMirror(Buffer.from(JSON.stringify({ engines: rows })), 'YWJj', load, assert.fail), /differs/);
});
