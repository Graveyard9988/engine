import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createHash } from 'node:crypto';

const channel = '@entinyGramStorage';

export async function publishMirror(catalog, signature, load, send) {
  const { engines } = JSON.parse(catalog);
  const host = engines[0].hostBuild;
  if (!/^[a-f0-9]{40}$/.test(host) || ![2, 4].includes(engines.length)) throw Error('Unexpected engine pair');
  const index = ['#eg' + host, catalog.toString('base64'), signature.trim()];
  if (index.join('\n').length + 48 > 4096) throw Error('Telegram index too large');
  const groups = engines.length === 2 ? [engines] :
    ['arm64-v8a', 'armeabi-v7a'].map(abi => engines.filter(e => e.abi === abi));
  const albums = await Promise.all(groups.map(pair => prepareAlbum(pair, load)));
  for (const album of albums) {
    const messages = await send('sendMediaGroup', album);
    for (const id of ['inugram', 'extera']) {
      const file = album.get(id);
      const post = messages.find(m => m.document?.file_name === file.name && m.document.file_size === file.size);
      if (!Number.isSafeInteger(post?.message_id) || post.message_id <= 0 || index.includes(post.message_id))
        throw Error('Missing Telegram document');
      index.push(post.message_id);
    }
  }
  const publish = lines => send('sendMessage', new URLSearchParams({
    chat_id: channel, disable_notification: 'true', text: lines.join('\n'),
  }));
  if (groups.length === 2) await publish(index.slice(0, 5));
  return publish(index);
}

async function prepareAlbum(engines, load) {
  const host = engines[0]?.hostBuild;
  if (engines.length !== 2 || !/^[a-f0-9]{40}$/.test(host)) throw Error('Unexpected engine pair');
  const album = new FormData();
  album.set('chat_id', channel);
  album.set('disable_notification', 'true');
  const media = [];
  const ids = ['inugram', 'extera'];
  for (const id of ids) {
    const entry = engines.find(e => e.id === id);
    if (entry?.hostBuild !== host || !/^[\w.-]+\.egengine$/.test(entry.asset) || entry.size > 50_000_000)
      throw Error('Invalid Telegram engine document');
    const data = await load(entry.asset);
    if (data.length !== entry.size || createHash('sha256').update(data).digest('hex') !== entry.sha256)
      throw Error('Engine differs from signed catalog');
    album.set(id, new Blob([data], { type: 'application/octet-stream' }), entry.asset);
    media.push({ type: 'document', media: 'attach://' + id });
  }
  album.set('media', JSON.stringify(media));
  return album;
}

async function send(method, body) {
  const token = process.env.ENGINE_MIRROR_BOT_TOKEN;
  const response = await fetch(`https://api.telegram.org/bot${token}/${method}`, {
    method: 'POST', body, redirect: 'error', signal: AbortSignal.timeout(120000),
  });
  const reply = await response.json();
  if (!response.ok || !reply.ok) throw Error(`Telegram ${method} failed (${response.status})`);
  return reply.result;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (!process.env.ENGINE_MIRROR_BOT_TOKEN) {
    console.log('::warning::Telegram mirror disabled until ENGINE_MIRROR_BOT_TOKEN is configured');
  } else {
    const post = await publishMirror(await readFile('signed/catalog.json'), await readFile('signed/catalog.sig', 'ascii'),
      name => readFile(join('packs', name)), send);
    console.log('Published https://t.me/entinyGramStorage/' + post.message_id);
  }
}
