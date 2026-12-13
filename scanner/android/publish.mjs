import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

export async function publish(abi, digest, token) {
  if (!token || !['arm64-v8a', 'armeabi-v7a', 'x86_64'].includes(abi) || !/^[a-f0-9]{64}$/.test(digest))
    throw Error('Expected ABI, SHA-256 and ENGINE_MIRROR_BOT_TOKEN');
  const data = await readFile(new URL(`../modules/${abi}/${digest}.so`, import.meta.url));
  if (data.length > 8 * 1024 * 1024 || createHash('sha256').update(data).digest('hex') !== digest)
    throw Error('Scanner digest or size mismatch');
  const name = `scanner_${digest.slice(0, 32)}.bin`;
  const caption = `#scanner${digest.slice(0, 32)}\nentinyGram plugin scanner · ${abi}\nSHA-256 ${digest}`;
  const body = new FormData();
  body.set('document', new Blob([data], { type: 'application/octet-stream' }), name);
  body.set('caption', caption);
  body.set('disable_notification', 'true');
  body.set('chat_id', '@entinyGramStorage');
  const response = await fetch(`https://api.telegram.org/bot${token}/sendDocument`, {
    method: 'POST', body, redirect: 'error', signal: AbortSignal.timeout(90000),
  });
  const { ok, result } = await response.json();
  if (!ok || result.document.file_name !== name || result.document.file_size !== data.length || result.caption !== caption)
    throw Error('Verify the Telegram post before retrying');
  console.log(`https://t.me/entinyGramStorage/${result.message_id}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await publish(process.argv[2], process.argv[3], process.env.ENGINE_MIRROR_BOT_TOKEN);
