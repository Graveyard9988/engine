import { createPublicKey } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { prepare, signPair } from './release.mjs';
import { verifyCatalog } from './engine-catalog.mjs';

const { HOST, VERSION, GITHUB_RUN_ID, ENGINE_SIGNING_KEY, GITHUB_REF, GITHUB_EVENT_NAME, GITHUB_REPOSITORY } = process.env;
if (GITHUB_REF !== 'refs/heads/main' || GITHUB_EVENT_NAME !== 'workflow_dispatch' || GITHUB_REPOSITORY !== 'entinyGram/engine')
  throw Error('Only the main release workflow may sign an extension');
const pinned = createPublicKey({ type: 'spki', format: 'der', key: Buffer.from(await readFile('public-key.spki', 'ascii'), 'base64') });
const previous = verifyCatalog(await readFile('previous/catalog.json'), await readFile('previous/catalog.sig', 'ascii'), pinned);
const sequence = Number(GITHUB_RUN_ID);
if (previous.engines.length !== 2 || previous.sequence >= sequence || !/^\d+\.\d+\.\d+$/.test(VERSION))
  throw Error('Expected an older, stable ARM64 pair');
const oldHost = previous.engines[0].hostBuild;
const catalog = await prepare('packs', oldHost, VERSION, sequence);
if (HOST === oldHost || JSON.stringify(catalog.engines) !== JSON.stringify(previous.engines))
  throw Error('Published ARM64 packages must remain identical');
const arm7 = await prepare('packs', HOST, VERSION, sequence, catalog.generatedAt, 'armeabi-v7a');
catalog.engines.push(...arm7.engines);
await signPair('packs', 'signed', catalog, ENGINE_SIGNING_KEY, pinned);
