import assert from 'node:assert/strict';
import { createHash, generateKeyPairSync } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import test from 'node:test';
import { signCatalog, verifyCatalog } from './engine-catalog.mjs';
import { prepare } from './release.mjs';
import { inspect, newer, publish } from './update_release.mjs';

const host = '2'.repeat(40);
const old = '0.1.0-beta.3', version = '0.1.0-beta.4';
const now = 1797033600;
const keys = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
const digest = data => 'sha256:' + createHash('sha256').update(data).digest('hex');

async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'publish-engine-test-'));
  t.after(() => rm(dir, { force: true, recursive: true }));
  const signed = join(dir, 'signed');
  await mkdir(signed);
  const data = new Map();
  const release = { tag_name: 'engines-' + host, id: 1, immutable: false, prerelease: true, draft: false, assets: [] };
  const insert = (name, bytes) => {
    assert(!release.assets.some(asset => asset.name === name));
    const id = data.size + 1;
    data.set(id, bytes);
    release.assets.push({ id, name, state: 'uploaded', digest: digest(bytes), size: bytes.length });
  };
  const replace = (name, bytes) => {
    const a = release.assets.find(asset => asset.name === name);
    data.set(a.id, bytes);
    Object.assign(a, { size: bytes.length, digest: digest(bytes) });
  };
  for (const v of [old, version]) {
    for (const id of ['inugram', 'extera']) {
      const name = id + '-' + v + '-arm64-v8a.egengine';
      const bytes = Buffer.from(name);
      await writeFile(join(dir, name), bytes);
      if (v === old) insert(name, bytes);
    }
  }
  const previous = await prepare(dir, host, old, 10, now - 60);
  const next = await prepare(dir, host, version, 11, now);
  const currentSig = signCatalog(previous, keys.privateKey);
  insert('catalog.json', currentSig.bytes);
  insert('catalog.sig', Buffer.from(currentSig.signatureBase64));
  const sign = async (catalog = next, key = keys.privateKey) => {
    const { bytes, signatureBase64 } = signCatalog(catalog, key);
    await writeFile(join(signed, 'catalog.json'), bytes);
    await writeFile(join(signed, 'catalog.sig'), signatureBase64);
  };
  await sign();
  const options = { host, version, preview: true, key: keys.publicKey, sequence: 11, now };
  const operations = [];
  const remote = {
    release(tag) {
      assert.equal(tag, release.tag_name);
      return structuredClone(release);
    },
    read(asset) { return Buffer.from(data.get(asset.id)); },
    async upload(tag, path, name) {
      assert.equal(tag, release.tag_name);
      operations.push(['upload', name]);
      insert(name, await readFile(path));
    },
    rename(id, name) {
      assert(!release.assets.some(asset => asset.name === name), 'refused overwrite');
      const asset = release.assets.find(entry => entry.id === id);
      assert(!asset.name.endsWith('.egengine'));
      operations.push(['rename', asset.name, name]);
      asset.name = name;
    },
  };
  const live = () => {
    const read = name => remote.read(release.assets.find(asset => asset.name === name));
    return verifyCatalog(read('catalog.json'), read('catalog.sig').toString(), keys.publicKey, { now });
  };
  return { dir, signed, options, release, remote, operations, previous, next, sign, live, replace, insert,
    run: () => publish(remote, options, dir, signed) };
}

test('version comparison handles numeric suffixes, prereleases and stable releases', () => {
  for (const [a, b] of [['1.0.0', '1.0.0-rc.1'], ['1.0.0-beta.11', '1.0.0-beta.2'],
    ['1.0.0-rc.1', '1.0.0-beta.12'], ['1.0.0-beta.2', '1.0.0-beta'], ['1.10.0', '1.9.9'],
    ['1.0.0-alpha', '1.0.0-42']]) {
    assert(newer(a, b));
    assert(!newer(b, a));
    assert(!newer(a, a));
  }
  for (const invalid of ['0.1.01', '1.2', '1.0.0-1.', '1.0.0-beta.01', '1.0.0--..x']) {
    assert.throws(() => newer(invalid, old));
  }
});

for (const preview of [true, false]) {
  test('switches only verified metadata and retains old assets for ' + (preview ? 'preview' : 'release'), async t => {
    const f = await fixture(t);
    f.options.preview = f.release.prerelease = preview;
    assert.deepEqual(f.live(), f.previous);
    const result = await f.run();
    assert.equal(result.previous, old);
    assert.deepEqual(f.live(), f.next);
    assert.deepEqual(f.operations.map(op => op[0]), [...Array(4).fill('upload'), ...Array(4).fill('rename')]);
    assert(f.release.assets.some(a => a.name === 'catalog-10.json'));
    assert(f.release.assets.some(a => a.name === 'catalog-10.sig'));
    assert.equal(f.release.assets.filter(a => a.name.endsWith('.egengine')).length, 4);
    await assert.rejects(f.run(), /sequence/);
  });
}

test('rejects immutable, unpublished and wrong-channel targets before changing assets', async t => {
  for (const change of [{ draft: true }, { prerelease: false }, { immutable: true }]) {
    const f = await fixture(t);
    Object.assign(f.release, change);
    await assert.rejects(f.run(), /mutable release/);
    assert.equal(f.operations.length, 0);
  }
});

test('rejects old versions, lower sequence and a different signing key before uploads', async t => {
  for (const fields of [{ sequence: 10 }, { version: old }, { version: '0.1.0-beta.1' },
    { key: generateKeyPairSync('ec', { namedCurve: 'prime256v1' }).publicKey }]) {
    const f = await fixture(t);
    Object.assign(f.options, fields);
    await assert.rejects(f.run(), /increase|signature rejected/);
    assert.equal(f.operations.length, 0);
  }
});

test('signed old metadata can be renewed after expiry without accepting an expired new catalog', async t => {
  const f = await fixture(t);
  const historic = { ...f.previous, generatedAt: now - 1000, expiresAt: now - 10 };
  const signed = signCatalog(historic, keys.privateKey);
  f.replace('catalog.json', signed.bytes);
  f.replace('catalog.sig', Buffer.from(signed.signatureBase64));
  assert.equal((await inspect(f.remote, f.options)).previous.sequence, 10);
  await f.sign({ ...f.next, generatedAt: now - 90, expiresAt: now - 1 });
  await assert.rejects(f.run(), /expired/);
  assert.equal(f.operations.length, 0);
});

test('fails closed on unsigned, mismatched or incomplete packages and catalogs', async t => {
  const bad = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  for (const mutate of [
    f => f.replace('catalog.json', Buffer.from('{}')),
    f => f.release.assets.splice(0, 1),
    f => f.sign(f.next, bad.privateKey),
    f => f.sign({ ...f.next, engines: f.next.engines.slice(1) }),
    f => f.sign({ ...f.next, engines: f.next.engines.map(e => ({ ...e, hostBuild: 'a'.repeat(40) })) }),
    f => f.sign({ ...f.next, sequence: 12 }),
    f => writeFile(join(f.dir, f.next.engines[1].asset), 'changed'),
    f => f.insert(f.next.engines[0].asset, Buffer.from('wrong')),
    f => f.insert('catalog-10.sig', Buffer.from('old')),
  ]) {
    const f = await fixture(t);
    await mutate(f);
    await assert.rejects(f.run());
    assert.equal(f.operations.length, 0);
  }
});

test('rechecks remote digests and catalog identity before any rename', async t => {
  for (const index of [0, 2, 4, 6]) {
    const f = await fixture(t);
    const upload = f.remote.upload;
    f.remote.upload = async (...args) => {
      await upload(...args);
      if (f.operations.length === 4) f.release.assets[index].digest = digest(Buffer.from('wrong'));
    };
    await assert.rejects(f.run());
    assert(!f.operations.some(op => op[0] === 'rename'));
  }
});

test('partial upload is retryable without clobbering an earlier upload', async t => {
  const f = await fixture(t);
  const upload = f.remote.upload;
  f.remote.upload = async (...args) => {
    if (f.operations.length === 2) throw Error('disconnected');
    await upload(...args);
  };
  await assert.rejects(f.run(), /disconnected/);
  assert.deepEqual(f.live(), f.previous);
  f.remote.upload = upload;
  await f.run();
  assert.deepEqual(f.live(), f.next);
  assert.equal(f.operations.filter(op => op[0] === 'upload').length, 4);
});

for (const lostResponse of [false, true]) {
  test('recovers each metadata transition ' + (lostResponse ? 'after' : 'before') + ' a server write', async t => {
    for (let at = 1; at <= 4; at++) {
      const f = await fixture(t);
      const move = f.remote.rename;
      let step = 0;
      f.remote.rename = (...args) => {
        if (++step === at) {
          if (lostResponse) move(...args);
          throw Error('network failure');
        }
        move(...args);
      };
      if (lostResponse && at === 4) {
        await f.run();
      } else {
        await assert.rejects(f.run(), /network failure/);
        assert.deepEqual(f.live(), f.previous);
        await f.run();
      }
      assert.deepEqual(f.live(), f.next);
    }
  });
}
