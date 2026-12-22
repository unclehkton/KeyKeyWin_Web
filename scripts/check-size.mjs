import { readdir, stat } from 'node:fs/promises';
import { join, relative, resolve } from 'node:path';

const DEFAULT_BUDGET = 25 * 1024 * 1024;
let dir = resolve(import.meta.dirname, '../public');
let budget = DEFAULT_BUDGET;

const files = [];
async function collect(directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) await collect(path);
    else if (entry.isFile()) files.push({ name: relative(dir, path), size: (await stat(path)).size });
    else throw new Error(`Unsupported entry in static site: ${relative(dir, path)}`);
  }
}

try {
  for (let i = 2; i < process.argv.length; i++) {
    const option = process.argv[i];
    const value = process.argv[++i];
    if (!value) throw new Error(`Missing value for ${option}`);
    if (option === '--dir') dir = resolve(value);
    else if (option === '--budget' && /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value)))
      budget = Number(value);
    else throw new Error(`Invalid option or value: ${option} ${value}`);
  }
  await collect(dir);
  files.sort((a, b) => b.size - a.size || a.name.localeCompare(b.name));
  const total = files.reduce((sum, file) => sum + file.size, 0);
  console.log(`Largest files in ${dir} (up to 10):`);
  for (const file of files.slice(0, 10)) console.log(`  ${file.name}: ${file.size} bytes`);
  console.log(`Total: ${total} bytes (limit: ${budget} bytes)`);
  console.log(`Budget usage: ${(total / budget * 100).toFixed(2)}%`);

  for (const file of files.filter(file => file.size > budget))
    console.error(`${file.name} exceeds per-file limit by ${file.size - budget} bytes (${file.size} > ${budget})`);
  if (total > budget)
    console.error(`Total exceeds budget by ${total - budget} bytes (${total} > ${budget})`);
  if (total > budget) process.exitCode = 1;
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
