import { createHash, createPublicKey } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export function trustedKey(encoded) {
  if (typeof encoded !== 'string' || !/^[A-Za-z0-9+/]{122}==$/.test(encoded)) {
    throw new Error('ENGINE_PUBLIC_KEY must contain one Base64 DER P-256 SubjectPublicKeyInfo');
  }
  const key = createPublicKey({ key: Buffer.from(encoded, 'base64'), type: 'spki', format: 'der' });
  const canonical = key.export({ type: 'spki', format: 'der' });
  if (key.asymmetricKeyType !== 'ec' || key.asymmetricKeyDetails?.namedCurve !== 'prime256v1' ||
      canonical.toString('base64') !== encoded) throw new Error('Invalid engine trust anchor');
  return key;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const key = trustedKey(readFileSync(new URL('../../src/engine/public-key.spki', import.meta.url), 'ascii').trim());
  const bytes = key.export({ type: 'spki', format: 'der' });
  console.log('Engine key SHA-256', createHash('sha256').update(bytes).digest('hex'));
}
