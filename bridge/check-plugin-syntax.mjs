import { execFileSync } from 'node:child_process';
import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../src/native/src/', import.meta.url));
const scripts = readdirSync(root, { recursive: true }).filter(file => file.endsWith('.js')).sort();
if (!scripts.length) throw new Error('No plugin runtime scripts found');
for (const file of scripts) {
  execFileSync(process.execPath, ['--check', join(root, file)], { stdio: 'inherit' });
}
console.log('Checked', scripts.length, 'JavaScript runtime files');
