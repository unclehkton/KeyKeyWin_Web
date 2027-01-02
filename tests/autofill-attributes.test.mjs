// Every field in the shipped pages opts out of browser autofill, password managers, autocorrect,
// autocapitalisation and spellcheck. Chrome and the password extensions offer "Contact info" over a
// plain text field, and a phone keyboard must not rewrite a Cantonese romanisation.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';

const publicDir = new URL('../public/', import.meta.url);

const textFields = html =>
  [...html.matchAll(/<(input|textarea)\b[^>]*>/g)].map(([tag]) => tag);

const required = tag => {
  const missing = [];
  for (const [name, pattern] of [
    ['autocomplete="off"', /[\s"]autocomplete="off"/],
    ['autocorrect="off"', /[\s"]autocorrect="off"/],
    ['autocapitalize="off"', /[\s"]autocapitalize="off"/],
    ['spellcheck="false"', /[\s"]spellcheck="false"/],
    ['data-1p-ignore', /[\s"]data-1p-ignore(=|[\s>])/],
    ['data-lpignore="true"', /[\s"]data-lpignore="true"/],
    ['data-form-type="other"', /[\s"]data-form-type="other"/],
  ])
    if (!pattern.test(tag)) missing.push(name);
  return missing;
};

test('every input and textarea in the shipped pages opts out of autofill and text rewriting', async () => {
  const pages = (await readdir(publicDir, { recursive: true }))
    .filter(name => /\.html$/.test(name));
  assert.ok(pages.includes('index.html'));
  let seen = 0;
  for (const page of pages) {
    const html = await readFile(new URL(page, publicDir), 'utf8');
    for (const tag of textFields(html)) {
      seen += 1;
      const missing = required(tag);
      assert.deepEqual(missing, [], `${page}: <${tag.slice(1, tag.indexOf(' '))} …> is missing ${missing.join(', ')}`);
    }
  }
  assert.ok(seen >= 5, `the guard read ${seen} fields; index.html holds five`);
});

test('the editor, the code field and every other index.html field carry each attribute by name', async () => {
  const html = await readFile(new URL('index.html', publicDir), 'utf8');
  const tags = textFields(html);
  const idOf = tag => / id="([^"]+)"/.exec(tag)?.[1];
  assert.deepEqual(tags.map(idOf).sort(), ['abbrev', 'code', 'editor', 'english', 'import-cin', 'pronunciation']);

  const attributes = ['autocomplete', 'autocorrect', 'autocapitalize', 'spellcheck', 'data-lpignore', 'data-form-type'];
  for (const tag of tags) {
    const attrs = Object.fromEntries([...tag.matchAll(/([\w-]+)="([^"]*)"/g)].map(([, name, value]) => [name, value]));
    assert.deepEqual(
      attributes.map(name => attrs[name]),
      ['off', 'off', 'off', 'false', 'true', 'other'],
      `<${idOf(tag)}> has a wrong value: ${tag}`,
    );
    assert.match(tag, / data-1p-ignore[ =>]/);
    assert.equal(tag.match(/data-1p-ignore(="[^"]*")?/g)?.length, 1, `<${idOf(tag)}> declares data-1p-ignore once`);
  }
});
