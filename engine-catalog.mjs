#!/usr/bin/env node
import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { constants } from 'node:fs';
import { open, readFile, writeFile, mkdir, unlink } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { pathToFileURL } from 'node:url';

export const LIMITS = Object.freeze({ catalogBytes: 64 * 1024, packageBytes: 128 * 1024 * 1024, entries: 64 });
export const FIRST_PARTY_REPO = 'entinyGram/engine';
const ENGINE_IDS = new Set(['extera', 'inugram']);
const ABIS = new Set(['arm64-v8a', 'armeabi-v7a', 'x86_64']);
const CATALOG_KEYS = ['schema', 'sequence', 'generatedAt', 'expiresAt', 'engines'];
const ENTRY_KEYS = ['id', 'version', 'hostBuild', 'hostApi', 'abi', 'minAndroidApi', 'maxAndroidApi', 'releaseTag', 'asset', 'sha256', 'size'];
const token = /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$/;
const hostToken = /^[A-Za-z0-9][A-Za-z0-9._:+-]{0,127}$/;
const assetToken = /^[A-Za-z0-9][A-Za-z0-9._-]{0,119}\.egengine$/;
function check(ok, message) { if (!ok) throw new Error(message); }
function integer(value, min, max, name) {
  check(Number.isSafeInteger(value) && value >= min && value <= max, `Invalid ${name}`);
}
function exactKeys(value, expected, name) {
  check(value !== null && typeof value === 'object' && !Array.isArray(value), `Invalid ${name}`);
  const keys = Object.keys(value);
  check(keys.length === expected.length && expected.every(k => Object.hasOwn(value, k)), `Unexpected or missing ${name} fields`);
}
export function parseJson(bytes) {
  check(Buffer.isBuffer(bytes) || bytes instanceof Uint8Array, 'Expected JSON bytes');
  check(bytes.length <= LIMITS.catalogBytes, 'Catalog exceeds 64 KiB');
  const input = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  let i = 0;
  function ws() { while (/^[\t\r\n ]$/.test(input[i] ?? '')) i++; }
  function str() {
    check(input[i] === '"', 'Expected JSON string');
    const start = i++;
    while (i < input.length) {
      if (input[i] === '\\') { i += 2; continue; }
      if (input[i++] === '"') return JSON.parse(input.slice(start, i));
    }
    throw new Error('Unterminated JSON string');
  }
  function val(depth) {
    check(depth <= 16, 'JSON too deeply nested');
    ws();
    if (input[i] === '{') {
      i++; ws(); const keys = new Set();
      if (input[i] === '}') { i++; return; }
      while (true) {
        ws(); const k = str();
        check(!keys.has(k), 'Duplicate JSON key'); keys.add(k); ws();
        check(input[i++] === ':', 'Expected JSON colon'); val(depth + 1); ws();
        const end = input[i++]; if (end === '}') return;
        check(end === ',', 'Expected JSON comma');
      }
    }
    if (input[i] === '[') {
      i++; ws(); if (input[i] === ']') { i++; return; }
      while (true) { val(depth + 1); ws(); const end = input[i++]; if (end === ']') return; check(end === ',', 'Expected JSON comma'); }
    }
    if (input[i] === '"') { str(); return; }
    const m = input.slice(i).match(/^(?:null|true|false|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/);
    check(m, 'Invalid JSON value'); i += m[0].length;
  }
  val(0); ws(); check(i === input.length, 'Trailing JSON data');
  return JSON.parse(input);
}
export function validateCatalog(catalog) {
  exactKeys(catalog, CATALOG_KEYS, 'catalog');
  check(catalog.schema === 1, 'Unsupported catalog schema');
  integer(catalog.sequence, 1, Number.MAX_SAFE_INTEGER, 'sequence');
  integer(catalog.generatedAt, 1, Number.MAX_SAFE_INTEGER, 'generatedAt');
  integer(catalog.expiresAt, catalog.generatedAt + 1, Number.MAX_SAFE_INTEGER, 'expiresAt');
  check(Array.isArray(catalog.engines) && catalog.engines.length <= LIMITS.entries, 'Invalid engines list');
  const identities = new Set();
  for (const e of catalog.engines) {
    exactKeys(e, ENTRY_KEYS, 'engine');
    check(ENGINE_IDS.has(e.id), 'Unsupported engine');
    check(typeof e.version === 'string' && token.test(e.version), 'Invalid engine version');
    check(typeof e.hostBuild === 'string' && hostToken.test(e.hostBuild), 'Invalid hostBuild');
    integer(e.hostApi, 1, 65535, 'hostApi'); check(ABIS.has(e.abi), 'Unsupported ABI');
    integer(e.minAndroidApi, 24, 1000, 'minAndroidApi');
    integer(e.maxAndroidApi, e.minAndroidApi, 1000, 'maxAndroidApi');
    check(typeof e.releaseTag === 'string' && token.test(e.releaseTag), 'Invalid releaseTag');
    check(typeof e.asset === 'string' && assetToken.test(e.asset), 'Invalid asset basename');
    check(typeof e.sha256 === 'string' && /^[0-9a-f]{64}$/.test(e.sha256), 'Invalid SHA-256');
    integer(e.size, 1, LIMITS.packageBytes, 'package size');
    const identity = JSON.stringify([e.id, e.hostBuild, e.hostApi, e.abi]);
    check(!identities.has(identity), 'Duplicate engine target'); identities.add(identity);
  }
  return catalog;
}
function requireP256(key, type) {
  check(key.type === type && key.asymmetricKeyType === 'ec' && key.asymmetricKeyDetails?.namedCurve === 'prime256v1', 'Key must be ECDSA P-256');
  return key;
}
function publicKey(input) {
  const key = input?.type === 'public' ? input : createPublicKey(input);
  return requireP256(key, 'public');
}
function privateKey(input) {
  if (typeof input === 'string' || Buffer.isBuffer(input)) {
    check(String(input).startsWith('-----BEGIN PRIVATE KEY-----'), 'Private key must be PKCS#8 PEM');
  }
  const key = input?.type === 'private' ? input : createPrivateKey(input);
  return requireP256(key, 'private');
}
export function signCatalog(catalog, pkcs8Key) {
  validateCatalog(catalog);
  const bytes = Buffer.from(JSON.stringify(catalog) + '\n', 'utf8');
  check(bytes.length <= LIMITS.catalogBytes, 'Catalog exceeds 64 KiB');
  const signature = sign('sha256', bytes, { key: privateKey(pkcs8Key), dsaEncoding: 'der' });
  return { bytes, signatureBase64: signature.toString('base64') + '\n' };
}
export function verifyCatalog(bytes, signatureBase64, spkiKey, { now = Math.floor(Date.now() / 1000), minSequence = 1 } = {}) {
  check(bytes.length > 0 && bytes.length <= LIMITS.catalogBytes, 'Invalid catalog size');
  integer(now, 1, Number.MAX_SAFE_INTEGER, 'clock'); integer(minSequence, 1, Number.MAX_SAFE_INTEGER, 'minimum sequence');
  check(typeof signatureBase64 === 'string' && signatureBase64.length <= 128, 'Invalid signature encoding');
  const encoded = signatureBase64.endsWith('\n') ? signatureBase64.slice(0, -1) : signatureBase64;
  check(/^[A-Za-z0-9+/]+={0,2}$/.test(encoded), 'Invalid signature encoding');
  const signature = Buffer.from(encoded, 'base64');
  check(signature.toString('base64') === encoded && signature.length >= 8 && signature.length <= 72, 'Invalid signature encoding');
  check(verify('sha256', bytes, { key: publicKey(spkiKey), dsaEncoding: 'der' }, signature), 'Catalog signature rejected');
  const catalog = validateCatalog(parseJson(bytes));
  check(catalog.sequence >= minSequence, 'Catalog rollback rejected');
  check(catalog.generatedAt <= now + 300, 'Catalog is from the future');
  check(catalog.expiresAt > now, 'Catalog expired');
  return catalog;
}
export function selectEngine(catalog, target) {
  validateCatalog(catalog);
  check(ENGINE_IDS.has(target.engineId), 'Unsupported requested engine');
  check(typeof target.hostBuild === 'string' && hostToken.test(target.hostBuild), 'Invalid target hostBuild');
  integer(target.hostApi, 1, 65535, 'target hostApi');
  check(ABIS.has(target.abi), 'Unsupported process ABI');
  integer(target.androidApi, 24, 1000, 'target Android API');
  const entry = catalog.engines.find(e => e.id === target.engineId && e.hostBuild === target.hostBuild && e.hostApi === target.hostApi && e.abi === target.abi && target.androidApi >= e.minAndroidApi && target.androidApi <= e.maxAndroidApi);
  check(entry, 'No compatible engine for this exact host build and process ABI');
  return entry;
}
export function artifactUrl(entry) {
  check(token.test(entry.releaseTag) && assetToken.test(entry.asset), 'Unsafe release asset');
  return `https://github.com/${FIRST_PARTY_REPO}/releases/download/${entry.releaseTag}/${entry.asset}`;
}
export async function digestPackage(path) {
  const handle = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const before = await handle.stat();
    check(before.isFile() && before.size > 0 && before.size <= LIMITS.packageBytes, 'Invalid package size or file type');
    const hash = createHash('sha256'), chunk = Buffer.alloc(64 * 1024); let total = 0;
    while (true) {
      const { bytesRead } = await handle.read(chunk, 0, chunk.length, null); if (!bytesRead) break;
      total += bytesRead; check(total <= LIMITS.packageBytes, 'Package exceeds 128 MiB'); hash.update(chunk.subarray(0, bytesRead));
    }
    const after = await handle.stat();
    check(total === before.size && after.size === before.size && after.mtimeMs === before.mtimeMs && after.ctimeMs === before.ctimeMs, 'Package changed while reading');
    return { size: total, sha256: hash.digest('hex') };
  } finally { await handle.close(); }
}
export async function verifyPackage(path, entry) {
  const actual = await digestPackage(path);
  check(actual.size === entry.size && actual.sha256 === entry.sha256, 'Package digest or size rejected');
  return actual;
}
async function boundedRead(path, max) {
  const handle = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const st = await handle.stat(); check(st.isFile() && st.size <= max, 'Input too large or not a regular file');
    const buf = Buffer.alloc(max + 1); let n = 0;
    while (n < buf.length) { const r = await handle.read(buf, n, buf.length - n, null); if (!r.bytesRead) break; n += r.bytesRead; }
    check(n <= max, 'Input too large'); return buf.subarray(0, n);
  } finally { await handle.close(); }
}
function args(argv, allowed, required) {
  const result = Object.create(null);
  for (let i = 0; i < argv.length; i += 2) {
    const flag = argv[i]; check(allowed.includes(flag) && !Object.hasOwn(result, flag) && typeof argv[i + 1] === 'string' && !argv[i + 1].startsWith('--'), `Invalid argument: ${flag}`); result[flag] = argv[i + 1];
  }
  for (const flag of required) check(Object.hasOwn(result, flag), `Missing ${flag}`);
  return result;
}
export async function main(argv) {
  const [cmd, ...rest] = argv;
  if (cmd === 'digest') {
    check(rest.length === 1, 'Usage: digest PACKAGE'); console.log(JSON.stringify(await digestPackage(rest[0]))); return;
  }
  if (cmd === 'sign') {
    const a = args(rest, ['--input', '--private-key', '--out-dir'], ['--input', '--private-key', '--out-dir']);
    const catalog = validateCatalog(parseJson(await boundedRead(a['--input'], LIMITS.catalogBytes)));
    const result = signCatalog(catalog, await boundedRead(a['--private-key'], 16384));
    await mkdir(a['--out-dir'], { recursive: true, mode: 0o700 });
    const out = join(a['--out-dir'], 'catalog.json'), sig = join(a['--out-dir'], 'catalog.sig');
    await writeFile(out, result.bytes, { flag: 'wx', mode: 0o644 });
    try { await writeFile(sig, result.signatureBase64, { flag: 'wx', mode: 0o644 }); }
    catch (error) { await unlink(out); throw error; }
    console.log('Signed catalog.json and catalog.sig. No key copied.'); return;
  }
  if (cmd === 'verify') {
    const required = ['--catalog', '--signature', '--public-key', '--engine', '--host-build', '--host-api', '--abi', '--android-api', '--min-sequence', '--package'];
    const a = args(rest, [...required, '--now'], required);
    const pub = await boundedRead(a['--public-key'], 16384);
    check(String(pub).startsWith('-----BEGIN PUBLIC KEY-----'), 'Public key must be X.509 SPKI PEM');
    const catalog = verifyCatalog(await boundedRead(a['--catalog'], LIMITS.catalogBytes), String(await boundedRead(a['--signature'], 128)), pub, { now: a['--now'] === undefined ? Math.floor(Date.now() / 1000) : Number(a['--now']), minSequence: Number(a['--min-sequence']) });
    const entry = selectEngine(catalog, { engineId: a['--engine'], hostBuild: a['--host-build'], hostApi: Number(a['--host-api']), abi: a['--abi'], androidApi: Number(a['--android-api']) });
    await verifyPackage(a['--package'], entry);
    console.log(JSON.stringify({ verified: true, id: entry.id, version: entry.version, hostBuild: entry.hostBuild, abi: entry.abi, sha256: entry.sha256, sequence: catalog.sequence, source: artifactUrl(entry), executable: false })); return;
  }
  throw new Error('Commands: digest PACKAGE | sign --input FILE --private-key PKCS8_PEM --out-dir DIR | verify --catalog FILE --signature FILE --public-key SPKI_PEM --engine ID --host-build ID --host-api N --abi ABI --android-api N --min-sequence N --package FILE [--now UNIX_SECONDS]');
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
