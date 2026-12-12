import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, sign, createHash } from 'node:crypto';
import { mkdtemp, writeFile, readFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { LIMITS, parseJson, validateCatalog, signCatalog, verifyCatalog, selectEngine, digestPackage, verifyPackage, artifactUrl } from './engine-catalog.mjs';

const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
const now = 1797033600;
const payload = Buffer.from('TEST ONLY: not executable and not an Android engine.\n');
const entry = { id: 'extera', version: '0.1.0-test', hostBuild: 'test-host-0123456789abcdef', hostApi: 1, abi: 'arm64-v8a', minAndroidApi: 24, maxAndroidApi: 37, releaseTag: 'test-20261212', asset: 'extera-arm64-test.egengine', sha256: createHash('sha256').update(payload).digest('hex'), size: payload.length };
const base = { schema: 1, sequence: 7, generatedAt: now - 60, expiresAt: now + 86400, engines: [entry] };
const target = { engineId: 'extera', hostBuild: entry.hostBuild, hostApi: 1, abi: 'arm64-v8a', androidApi: 37 };
const copy = () => structuredClone(base);
const signed = signCatalog(base, privateKey);
const verified = () => verifyCatalog(signed.bytes, signed.signatureBase64, publicKey, { now, minSequence: 7 });
function rawSigned(bytes) { return sign('sha256', bytes, { key: privateKey, dsaEncoding: 'der' }).toString('base64'); }

test('valid detached P-256 DER signature, exact target and source URL', () => {
  assert.deepEqual(selectEngine(verified(), target), entry);
  assert.equal(artifactUrl(entry), 'https://github.com/entinyGram/engine/releases/download/test-20261212/extera-arm64-test.egengine');
});
test('signature covers exact bytes including newline', () => {
  const changed = Buffer.concat([signed.bytes, Buffer.from(' ')]);
  assert.throws(() => verifyCatalog(changed, signed.signatureBase64, publicKey, { now }), /signature/);
});
test('wrong signing key rejected', () => {
  const other = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, other.publicKey, { now }), /signature/);
});
test('P-384 signing key rejected', () => {
  const other = generateKeyPairSync('ec', { namedCurve: 'secp384r1' });
  assert.throws(() => signCatalog(base, other.privateKey), /P-256/);
});
test('P-384 verification key rejected', () => {
  const other = generateKeyPairSync('ec', { namedCurve: 'secp384r1' });
  assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, other.publicKey, { now }), /P-256/);
});
test('base64 and empty/malformed signature rejected', () => {
  for (const sig of ['', '!!!!', 'AAAA\n\n', 'A'.repeat(132), 'AAAA']) assert.throws(() => verifyCatalog(signed.bytes, sig, publicKey, { now }));
});
test('catalog rollback rejected', () => assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, publicKey, { now, minSequence: 8 }), /rollback/));
test('expired catalog rejected at exact expiry', () => assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, publicKey, { now: base.expiresAt }), /expired/));
test('far future catalog rejected', () => assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, publicKey, { now: now - 1000 }), /future/));
test('invalid trusted verifier context rejected', () => {
  for (const options of [{ now: NaN }, { now, minSequence: 0 }, { now: '1' }]) assert.throws(() => verifyCatalog(signed.bytes, signed.signatureBase64, publicKey, options));
});
for (const [name, change] of [
  ['different exact host build', { hostBuild: 'other-host' }],
  ['different host API', { hostApi: 2 }],
  ['wrong process ABI', { abi: 'x86_64' }],
  ['unsupported ABI', { abi: 'armeabi-v7a' }],
  ['Android outside signed interval', { androidApi: 38 }],
  ['engine not in catalog', { engineId: 'inugram' }],
  ['unrecognized engine', { engineId: 'untrusted' }],
]) test(`reject ${name}`, () => assert.throws(() => selectEngine(verified(), { ...target, ...change })));
for (const [name, mutate] of [
  ['arbitrary URL', c => { c.engines[0].url = 'https://evil.invalid/a'; }],
  ['arbitrary entrypoint', c => { c.engines[0].entrypoint = 'Evil'; }],
  ['path traversal', c => { c.engines[0].asset = '../evil.egengine'; }],
  ['URL encoded path', c => { c.engines[0].asset = 'x%2fy.egengine'; }],
  ['tag path injection', c => { c.engines[0].releaseTag = 'v1/../../evil'; }],
  ['empty tag', c => { c.engines[0].releaseTag = ''; }],
  ['wrong artifact suffix', c => { c.engines[0].asset = 'engine.apk'; }],
  ['oversized package', c => { c.engines[0].size = LIMITS.packageBytes + 1; }],
  ['float size', c => { c.engines[0].size = 1.5; }],
  ['uppercase hash', c => { c.engines[0].sha256 = 'A'.repeat(64); }],
  ['missing field', c => { delete c.engines[0].hostBuild; }],
  ['unknown schema', c => { c.schema = 2; }],
  ['duplicate target', c => { c.engines.push({ ...c.engines[0], version: '0.2.0' }); }],
  ['reverse time interval', c => { c.expiresAt = c.generatedAt; }],
]) test(`schema rejects ${name}`, () => { const c = copy(); mutate(c); assert.throws(() => validateCatalog(c)); });
test('duplicate JSON keys including escaped forms rejected even with valid signature', () => {
  for (const json of ['{"x":1,"x":2}', '{"x":1,"\\u0078":2}']) assert.throws(() => parseJson(Buffer.from(json)), /Duplicate/);
  const bytes = Buffer.from(signed.bytes.toString().replace('"schema":1', '"schema":1,"schema":1'));
  assert.throws(() => verifyCatalog(bytes, rawSigned(bytes), publicKey, { now }), /Duplicate/);
});
test('invalid UTF-8, BOM, excessive nesting, trailing garbage rejected', () => {
  for (const bytes of [Buffer.from([0xff]), Buffer.from('\ufeff{}'), Buffer.from('['.repeat(20) + '0' + ']'.repeat(20)), Buffer.from('{} true')]) assert.throws(() => parseJson(bytes));
});
test('64 KiB catalog limit enforced', () => assert.throws(() => verifyCatalog(Buffer.alloc(LIMITS.catalogBytes + 1), signed.signatureBase64, publicKey, { now }), /size/));
test('package hash accepts original, rejects modified bytes and false size', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'engine-catalog-test-'));
  try {
    const path = join(dir, 'test.egengine'); await writeFile(path, payload);
    assert.deepEqual(await digestPackage(path), { size: payload.length, sha256: entry.sha256 });
    await verifyPackage(path, entry);
    await assert.rejects(() => verifyPackage(path, { ...entry, size: entry.size + 1 }), /digest or size/);
    await writeFile(path, Buffer.from('X'.repeat(payload.length)));
    await assert.rejects(() => verifyPackage(path, entry), /digest or size/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});
test('empty, directory and symlink package rejected on Linux', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'engine-catalog-test-'));
  try {
    const file = join(dir, 'empty'); await writeFile(file, '');
    await assert.rejects(() => digestPackage(file)); await assert.rejects(() => digestPackage(dir));
    if (process.platform !== 'win32') { await writeFile(file, payload); await symlink(file, join(dir, 'link')); await assert.rejects(() => digestPackage(join(dir, 'link'))); }
  } finally { await rm(dir, { recursive: true, force: true }); }
});
test('CLI sign and verify succeeds, output not overwritten, no keys copied', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'engine-catalog-test-'));
  const cli = fileURLToPath(new URL('./engine-catalog.mjs', import.meta.url));
  try {
    await writeFile(join(dir, 'unsigned.json'), JSON.stringify(base));
    await writeFile(join(dir, 'private.pem'), privateKey.export({ type: 'pkcs8', format: 'pem' }), { mode: 0o600 });
    await writeFile(join(dir, 'public.pem'), publicKey.export({ type: 'spki', format: 'pem' }));
    await writeFile(join(dir, 'test.egengine'), payload);
    const signArgs = [cli, 'sign', '--input', join(dir, 'unsigned.json'), '--private-key', join(dir, 'private.pem'), '--out-dir', join(dir, 'out')];
    const result = spawnSync(process.execPath, signArgs, { encoding: 'utf8' }); assert.equal(result.status, 0, result.stderr);
    assert.notEqual(spawnSync(process.execPath, signArgs, { encoding: 'utf8' }).status, 0);
    const verifyArgs = [cli, 'verify', '--catalog', join(dir, 'out/catalog.json'), '--signature', join(dir, 'out/catalog.sig'), '--public-key', join(dir, 'public.pem'), '--engine', 'extera', '--host-build', target.hostBuild, '--host-api', '1', '--abi', 'arm64-v8a', '--android-api', '37', '--min-sequence', '7', '--package', join(dir, 'test.egengine'), '--now', String(now)];
    const checked = spawnSync(process.execPath, verifyArgs, { encoding: 'utf8' }); assert.equal(checked.status, 0, checked.stderr);
    assert.equal(JSON.parse(checked.stdout).verified, true);
    assert.equal(JSON.parse(checked.stdout).executable, false);
    assert.equal((await readFile(join(dir, 'out/catalog.json'))).includes(Buffer.from('PRIVATE KEY')), false);

  } finally { await rm(dir, { recursive: true, force: true }); }
});

const hasOpenSsl = spawnSync('openssl', ['version'], { encoding: 'utf8' }).status === 0;
test('optional independent OpenSSL verification of DER signature', { skip: !hasOpenSsl }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'engine-catalog-test-'));
  try {
    await writeFile(join(dir, 'catalog.json'), signed.bytes);
    await writeFile(join(dir, 'public.pem'), publicKey.export({ type: 'spki', format: 'pem' }));
    await writeFile(join(dir, 'signature.der'), Buffer.from(signed.signatureBase64, 'base64'));
    const result = spawnSync('openssl', ['dgst', '-sha256', '-verify', join(dir, 'public.pem'), '-signature', join(dir, 'signature.der'), join(dir, 'catalog.json')], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr); assert.match(result.stdout, /Verified OK/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});
