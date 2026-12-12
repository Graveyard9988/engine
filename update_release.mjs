import { execFileSync } from 'node:child_process';
import { createHash, createPublicKey } from 'node:crypto';
import { copyFile, mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { FIRST_PARTY_REPO, LIMITS, parseJson, verifyCatalog, verifyPackage } from './engine-catalog.mjs';
import { target } from './release.mjs';

const names = ['catalog.json', 'catalog.sig'];
const sha = data => createHash('sha256').update(data).digest('hex');

function check(condition, message) {
  if (!condition) throw new Error(message);
}

function parts(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*))?$/.exec(version);
  check(match && version.length <= 80, 'Invalid release version');
  const pre = match[4]?.split('.') ?? [];
  const fields = [...match.slice(1, 4), pre.length ? '0' : '1', ...pre];
  check(!fields.some(field => /^0\d+$/.test(field)), 'Noncanonical version number');
  return fields.map(field => /^\d+$/.test(field) ? BigInt(field) : field);
}

export function newer(version, previous) {
  const a = parts(version), b = parts(previous);
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    if (a[i] === b[i]) continue;
    if (typeof a[i] !== typeof b[i]) return typeof a[i] === 'string';
    return a[i] > b[i];
  }
  return a.length > b.length;
}

function assetMap(release, host, preview) {
  check(release.tag_name === 'engines-' + host && !release.draft && !release.immutable &&
    release.prerelease === preview, 'Expected a published, mutable release for this build and channel');
  check(Number.isSafeInteger(release.id) && release.id > 0 &&
    release.assets.every(asset => Number.isSafeInteger(asset.id) && asset.id > 0), 'Invalid release or asset id');
  const assets = new Map(release.assets.map(asset => [asset.name, asset]));
  check(assets.size === release.assets.length, 'Duplicate release assets');
  return assets;
}

function matches(asset, expected) {
  return asset?.state === 'uploaded' && asset.size === expected.size &&
    asset.digest === 'sha256:' + expected.sha256;
}

function verifyPair(catalog, host, version) {
  const binding = target(host, version);
  const ids = new Set(['inugram', 'extera']);
  for (const entry of catalog.engines) {
    check(ids.delete(entry.id) && Object.entries(binding).every(([k, v]) => entry[k] === v) &&
      entry.asset === [entry.id, version, binding.abi].join('-') + '.egengine', 'Unexpected signed engine target');
  }
  check(!ids.size, 'Incomplete engine pair');
}

function describe(data) {
  return { size: data.length, sha256: sha(data) };
}

function verifiedFiles(assets, entries) {
  for (const entry of entries) {
    check(matches(assets.get(entry.asset), entry), 'Release digest mismatch for ' + entry.asset);
  }
}

export async function inspect(remote, { host, version, preview, key, sequence, now }) {
  const { releaseTag } = target(host, version);
  const release = await remote.release(releaseTag);
  const assets = assetMap(release, host, preview);
  const [bytes, signature] = await Promise.all(names.map(async (name, i) => {
    const asset = assets.get(name);
    check(asset && asset.size > 0 && asset.size <= (i ? 128 : LIMITS.catalogBytes), 'Missing or invalid ' + name);
    const data = await remote.read(asset);
    check(matches(asset, describe(data)), 'Downloaded metadata differs from release');
    return data;
  }));
  const encoded = signature.toString('utf8');
  let previous;
  try {
    previous = verifyCatalog(bytes, encoded, key, { now });
  } catch (error) {
    if (error.message !== 'Catalog expired') throw error;
    previous = verifyCatalog(bytes, encoded, key, { now: parseJson(bytes).expiresAt - 1 });
  }
  check(previous.engines.length === 2, 'Incomplete published engine pair');
  const oldVersion = previous.engines[0].version;
  verifyPair(previous, host, oldVersion);
  verifiedFiles(assets, previous.engines);
  check(Number.isSafeInteger(sequence) && sequence > previous.sequence, 'Catalog sequence must increase');
  check(newer(version, oldVersion), 'Engine version must increase');
  return { release, assets, previous };
}

export async function publish(remote, options, packs, signed) {
  const { host, version, key, preview, sequence, now } = options;
  const { release, assets, previous } = await inspect(remote, options);
  const files = await Promise.all(names.map(name => readFile(join(signed, name))));
  const catalog = verifyCatalog(files[0], files[1].toString('utf8'), key, { now, minSequence: sequence });
  check(catalog.sequence === sequence && catalog.generatedAt >= previous.generatedAt, 'Unexpected catalog sequence or time');
  verifyPair(catalog, host, version);
  for (const row of catalog.engines) await verifyPackage(join(packs, row.asset), row);

  const metadata = names.map((name, i) => ({
    ...describe(files[i]), asset: 'next-' + sequence + '-' + sha(files[i]).slice(0, 16) + '-' + name,
    file: join(signed, name),
  }));
  const uploads = [...catalog.engines.map(row => ({ ...row, file: join(packs, row.asset) })), ...metadata];
  const archive = names.map(name => name.replace('catalog.', 'catalog-' + previous.sequence + '.'));
  check(!archive.some(name => assets.has(name)), 'Previous catalog backup already exists');
  for (const item of uploads) {
    const existing = assets.get(item.asset);
    check(!existing || matches(existing, item), 'Refusing to replace an existing versioned asset');
  }
  for (const item of uploads) {
    if (!assets.has(item.asset)) await remote.upload(release.tag_name, item.file, item.asset);
  }
  const readCurrent = async () => {
    const current = await remote.release(release.tag_name);
    check(current.id === release.id, 'Release changed during update');
    return assetMap(current, host, preview);
  };
  const staged = await readCurrent();
  check(!archive.some(name => staged.has(name)), 'Catalog backup changed during upload');
  verifiedFiles(staged, [...previous.engines, ...uploads]);
  for (const name of names) {
    const before = assets.get(name), after = staged.get(name);
    check(after?.id === before.id && after.digest === before.digest, 'Catalog changed during upload');
  }

  const moves = [
    ...names.map((name, i) => [staged.get(name), archive[i]]),
    ...metadata.map((entry, i) => [staged.get(entry.asset), names[i]]),
  ];
  const attempted = [];
  try {
    for (const [asset, to] of moves) {
      attempted.push([asset, to]);
      await remote.rename(asset.id, to);
    }
  } catch (error) {
    const current = await readCurrent();
    if (!moves.every(([asset, to]) => current.get(to)?.id === asset.id)) {
      for (const [asset, to] of attempted.reverse()) {
        if (current.get(to)?.id === asset.id) await remote.rename(asset.id, asset.name);
      }
      const restored = await readCurrent();
      check(names.every(name => restored.get(name)?.id === assets.get(name).id), 'Check release metadata manually');
      throw error;
    }
  }
  const live = await readCurrent();
  verifiedFiles(live, [...previous.engines, ...catalog.engines]);
  for (const [asset, name] of moves) {
    check(live.get(name)?.id === asset.id && live.get(name).digest === asset.digest, 'Verify final catalog assets');
  }
  return { previous: previous.engines[0].version, version, releaseTag: release.tag_name };
}

const api = 'repos/' + FIRST_PARTY_REPO + '/releases';
const gh = (...args) => execFileSync('gh', args, { maxBuffer: 8 * 1024 * 1024 });
const github = {
  release: tag => JSON.parse(gh('api', api + '/tags/' + tag)),
  read: asset => gh('api', api + '/assets/' + asset.id, '-H', 'Accept: application/octet-stream'),
  async upload(tag, file, name) {
    const temp = await mkdtemp(join(tmpdir(), 'engine-update-'));
    try {
      const path = basename(file) === name ? file : join(temp, name);
      if (path !== file) await copyFile(file, path);
      gh('release', 'upload', tag, '--repo', FIRST_PARTY_REPO, path);
    } finally {
      await rm(temp, { force: true, recursive: true });
    }
  },
  rename: (id, name) => gh('api', '--method', 'PATCH', api + '/assets/' + id, '-f', 'name=' + name),
};

async function main([mode, channel, ...extra]) {
  check(['--check', '--publish'].includes(mode) && ['preview', 'release'].includes(channel) && !extra.length,
    'Usage: node update_release.mjs --check|--publish preview|release');
  const env = process.env;
  check(env.GITHUB_REPOSITORY === FIRST_PARTY_REPO && env.GITHUB_REF === 'refs/heads/main' &&
    env.GITHUB_EVENT_NAME === 'workflow_dispatch' && env.UPDATE_EXISTING === 'true', 'Manual update on main required');
  const pin = (await readFile(new URL('./public-key.spki', import.meta.url), 'ascii')).trim();
  const key = createPublicKey({ type: 'spki', format: 'der', key: Buffer.from(pin, 'base64') });
  const options = { host: env.HOST, version: env.VERSION, key, sequence: Number(env.GITHUB_RUN_ID),
    preview: channel === 'preview', now: Math.floor(Date.now() / 1000) };
  if (mode === '--check') {
    const { previous, release } = await inspect(github, options);
    console.log('Update', release.tag_name, previous.engines[0].version, '→', options.version);
  } else {
    console.log(await publish(github, options, 'packs', 'signed'));
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
