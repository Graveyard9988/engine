import assert from 'node:assert/strict';
import { generateKeyPairSync } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import test from 'node:test';
import { verifyCatalog } from './engine-catalog.mjs';
import { prepare, signPair, target } from './release.mjs';

const host = 'a'.repeat(40);
const version = '1.0.0-rc.1';
const now = 1797033600;
const pair = () => generateKeyPairSync('ec', { namedCurve: 'prime256v1' });

async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'engine-release-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const id of ['inugram', 'extera']) {
    await writeFile(join(dir, [id, version, 'arm64-v8a.egengine'].join('-')), id);
  }
  const key = pair(), catalog = await prepare(dir, host, version, 11, now);
  const out = join(dir, 'signed');
  const sign = (pin = key.publicKey) => signPair(dir, out, catalog, key.privateKey, pin, now);
  return { dir, key, out, catalog, sign };
}

test('only full host commits and safe package names are accepted', () => {
  assert.throws(() => target('main', version));
  assert.throws(() => target(host, '../redirect'));
  assert.throws(() => target(host, '1.0.0-' + 'a'.repeat(90)));
  assert.deepEqual(target(host, version), { hostBuild: host, version, releaseTag: 'engines-' + host,
    abi: 'arm64-v8a', hostApi: 1, minAndroidApi: 26, maxAndroidApi: 37 });
});

test('the release pairs both runtimes with one host, sequence and signing key', async t => {
  const { sign, key, out, catalog } = await fixture(t);
  await sign();
  const bytes = await readFile(join(out, 'catalog.json'));
  const signature = await readFile(join(out, 'catalog.sig'), 'utf8');
  assert.deepEqual(verifyCatalog(bytes, signature, key.publicKey, { now, minSequence: 11 }), catalog);
  assert.deepEqual(catalog.engines.map(e => e.id), ['inugram', 'extera']);
  assert.throws(() => verifyCatalog(bytes, signature, key.publicKey, { now, minSequence: 12 }), /rollback/);
  await assert.rejects(sign(), /EEXIST/);
});

test('an incorrect publisher key cannot produce a release', async t => {
  const { sign, out } = await fixture(t);
  await assert.rejects(sign(pair().publicKey), /signature rejected/);
  await assert.rejects(readFile(join(out, 'catalog.sig')), /ENOENT/);
});

test('a package changed after review prevents output', async t => {
  const { dir, sign, out, catalog } = await fixture(t);
  await writeFile(join(dir, catalog.engines[0].asset), 'changed');
  await assert.rejects(sign(), /changed/);
  await assert.rejects(readFile(join(out, 'catalog.sig')), /ENOENT/);
});

test('release excludes partial pairs and tags other than the reviewed host', async t => {
  const { sign, catalog } = await fixture(t);
  catalog.engines[0].releaseTag = 'other-tag';
  await assert.rejects(sign(), /changed/);
  catalog.engines.pop();
  await assert.rejects(sign(), /changed/);
});

test('signing a second architecture preserves arm64 and rejects changes to either pair', async t => {
  const { dir, catalog, sign, key, out } = await fixture(t);
  const original = structuredClone(catalog.engines);
  for (const id of ['inugram', 'extera'])
    await writeFile(join(dir, id + '-' + version + '-armeabi-v7a.egengine'), id + '32');
  const arm = await prepare(dir, 'b'.repeat(40), version, catalog.sequence, now, 'armeabi-v7a');
  catalog.engines.push(...arm.engines);
  for (const i of [0, 3]) {
    catalog.engines[i].size++;
    await assert.rejects(sign(), /changed/);
    catalog.engines[i].size--;
  }
  await sign();
  const signed = verifyCatalog(await readFile(join(out, 'catalog.json')), await readFile(join(out, 'catalog.sig'), 'ascii'), key.publicKey, { now });
  assert.deepEqual(signed.engines, [...original, ...arm.engines]);
});
