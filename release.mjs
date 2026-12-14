import { createPublicKey, generateKeyPairSync } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { digestPackage, signCatalog, verifyCatalog, verifyPackage } from './engine-catalog.mjs';

const ids = ['inugram', 'extera'];
const abi = 'arm64-v8a';

function requireValue(ok, message) {
  if (!ok) throw new Error(message);
}

export function target(hostBuild, version) {
  requireValue(/^[a-f0-9]{40}$/.test(hostBuild), 'Expected the full Android commit SHA');
  requireValue(typeof version === 'string' && version.length <= 80 &&
    /^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$/.test(version), 'Invalid version');
  return { hostBuild, version, releaseTag: 'engines-' + hostBuild, abi, hostApi: 1, minAndroidApi: 26, maxAndroidApi: 37 };
}

export async function prepare(directory, host, version, sequence, now = Math.floor(Date.now() / 1000), architecture = abi) {
  requireValue([abi, 'armeabi-v7a'].includes(architecture), 'Unsupported architecture');
  const entry = { ...target(host, version), abi: architecture };
  const engines = [];
  for (const id of ids) {
    const asset = [id, version, architecture].join('-') + '.egengine';
    const digest = await digestPackage(join(directory, asset));
    engines.push({ id, ...entry, asset, ...digest });
  }
  return { schema: 1, sequence, generatedAt: now, expiresAt: now + 365 * 86400, engines };
}

export async function signPair(directory, output, catalog, privateKey, pinned, now = Math.floor(Date.now() / 1000)) {
  const { bytes, signatureBase64 } = signCatalog(catalog, privateKey);
  const verified = verifyCatalog(bytes, signatureBase64, pinned, { now, minSequence: catalog.sequence });
  const { hostBuild, version } = verified.engines[0];
  const expected = await prepare(directory, hostBuild, version, catalog.sequence, catalog.generatedAt);
  if (verified.engines.length === 4) {
    const arm7 = await prepare(directory, verified.engines[2].hostBuild, version, catalog.sequence, catalog.generatedAt, 'armeabi-v7a');
    expected.engines.push(...arm7.engines);
  }
  requireValue(JSON.stringify(expected) === JSON.stringify(verified), 'Engine pair changed before signing');
  for (const entry of verified.engines) await verifyPackage(join(directory, entry.asset), entry);
  await mkdir(output, { mode: 0o700 });
  await writeFile(join(output, 'catalog.json'), bytes, { flag: 'wx' });
  await writeFile(join(output, 'catalog.sig'), signatureBase64, { flag: 'wx' });
  await writeFile(join(output, 'public-key.spki.pem'), pinned.export({ type: 'spki', format: 'pem' }), { flag: 'wx' });
}

async function main([mode, directory, output, host, version, number, ...extra]) {
  requireValue(['--preview', '--release'].includes(mode) && extra.length === 0 && /^[1-9]\d*$/.test(number),
    'Usage: node release.mjs --preview|--release PACKS NEW_DIRECTORY HOST_SHA VERSION SEQUENCE');
  const catalog = await prepare(directory, host, version, Number(number));
  if (mode === '--preview') {
    const pair = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
    await signPair(directory, output, catalog, pair.privateKey, pair.publicKey);
    console.log('Preview signed with an ephemeral key. The official client will reject it.');
  } else {
    requireValue(process.env.GITHUB_REPOSITORY === 'entinyGram/engine' && process.env.GITHUB_REF === 'refs/heads/main' &&
      process.env.GITHUB_EVENT_NAME === 'workflow_dispatch', 'Production signing requires the main release workflow');
    const key = process.env.ENGINE_SIGNING_KEY;
    requireValue(key, 'Missing engine signing key');
    const encoded = (await readFile(new URL('./public-key.spki', import.meta.url), 'ascii')).trim();
    const pinned = createPublicKey({ type: 'spki', format: 'der', key: Buffer.from(encoded, 'base64') });
    await signPair(directory, output, catalog, key, pinned);
    console.log('Signed and verified both packages for', host);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
