// Run with node --test tests/test_book_map_links.js
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { beforeEach, afterEach, test } = require('node:test');

const PLUGIN = path.join(process.env.LAYOUT_ROOT ?? path.join(__dirname, '..'),
  'skeleton/.obsidian/plugins/book-map-links/main.js');

let root, notices, plugin, listeners;

/** The parts of Obsidian that the plugin uses, on a real folder. */
const obsidian = {
  Plugin: class {
    constructor(app) { this.app = app; }
    registerEvent() {}
  },
  Notice: class { constructor(text) { notices.push(text); } },
  normalizePath: (p) => p.replace(/\/+/g, '/').replace(/^\/|\/$/g, '').normalize('NFC') || '/',
};
const abs = (p) => path.join(root, p);
/** Finds the name on the disk for a normalized path, as the adapter does. */
const diskPath = (p) => p.split('/').reduce((dir, name) => {
  const names = fs.existsSync(dir) ? fs.readdirSync(dir) : [];
  return path.join(dir, names.find((n) => n.normalize('NFC') === name) ?? name);
}, root);

function write(p, text = 'test') {
  fs.mkdirSync(path.dirname(abs(p)), { recursive: true });
  fs.writeFileSync(abs(p), text);
}
const root_ = (relative) => ({ base: 'root', id: null, relative });
const desk_ = (relative) => ({ base: 'desk', id: null, relative });
/** A desk as serde_json writes it: floats keep their `.0`. */
const layout = (...sources) => {
  const card = (source, i) =>
    JSON.stringify({ source, x: '@', y: -12.25, scroll: 1234.5678901234567 }, null, 2)
      .replace('"@"', `${i * 628}.0`).replaceAll('\n', '\n    ');
  return `{\n  "cards": [\n    ${sources.map(card).join(',\n    ')}\n  ],\n` +
    '  "cx": 300.0,\n  "cy": 385.0,\n  "zoom": 0.18,\n  "height": 770.0\n}';
};
const read = (p) => fs.readFileSync(abs(p), 'utf8');

/** Renames as Obsidian does: the disk first, then the folder, then everything visible in it. */
function rename(from, to) {
  const disk = diskPath(from);
  fs.renameSync(disk, path.join(diskPath(path.dirname(to)), path.basename(to)));
  const emit = (f, t) => listeners.rename({ path: t }, f);
  emit(from, to);
  if (!fs.statSync(diskPath(to)).isDirectory()) return;
  for (const name of fs.readdirSync(diskPath(to), { recursive: true })) {
    if (!name.split('/').some((n) => n.startsWith('.'))) emit(`${from}/${name}`, `${to}/${name}`);
  }
}
/** Quits Obsidian, which waits for the work that is left. */
async function settle() {
  const work = [];
  listeners.quit({ addPromise: (p) => work.push(p) });
  await Promise.all(work);
}

beforeEach(() => {
  root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'book-map-links-')));
  notices = [];
  listeners = {};
  const on = (name, f) => { listeners[name] = f; };
  const adapter = { getBasePath: () => root, getFullPath: diskPath };
  const module = { exports: {} };
  // Obsidian also loads a plugin as a function of these names.
  new Function('require', 'module', 'exports', 'window', 'console', fs.readFileSync(PLUGIN, 'utf8'))(
    (name) => (name === 'obsidian' ? obsidian : require(name)), module, module.exports,
    globalThis, { error() {} });
  plugin = new module.exports({ vault: { adapter, on }, workspace: { on } });
  plugin.onload();
  for (const p of ['Library/本/本.pdf', 'attachments/図.png', 'Desks/卒論/訳.md', 'Desks/卒論/図/a.png', 'Desks/別/b.md']) write(p);
});
afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

const A = 'Desks/卒論/.bookmap.json';
const B = 'Desks/別/.bookmap.json';

test('a renamed file changes only its reference', async () => {
  write(A, layout(root_('Library/本/本.pdf'), root_('attachments/図.png'), desk_('訳.md')));
  rename('Library/本/本.pdf', 'Library/本/新しい本.pdf');
  await settle();
  assert.equal(read(A), layout(root_('Library/本/新しい本.pdf'), root_('attachments/図.png'), desk_('訳.md')));
  assert.deepEqual(notices, []);
  assert.deepEqual(fs.readdirSync(abs('Desks/卒論')).sort(), ['.bookmap.json', '図', '訳.md']);
});

test('the update runs without a quit', async () => {
  write(A, layout(root_('attachments/図.png')));
  rename('attachments/図.png', 'attachments/絵.png');
  const wanted = layout(root_('attachments/絵.png'));
  for (let i = 0; i < 100 && read(A) !== wanted; i++) await new Promise((r) => setTimeout(r, 50));
  assert.equal(read(A), wanted);
});

test('a renamed folder moves the references into it and not its namesakes', async () => {
  write('Library/本棚/c.pdf');
  write(A, layout(root_('Library/本/本.pdf'), root_('Library/本棚/c.pdf'), desk_('図/a.png')));
  rename('Library/本', 'Library/数学');
  rename('Desks/卒論/図', 'Desks/卒論/画像');
  await settle();
  assert.equal(read(A), layout(root_('Library/数学/本.pdf'), root_('Library/本棚/c.pdf'), desk_('画像/a.png')));
});

test('a file changes its base when it enters or leaves the desk', async () => {
  write(A, layout(root_('attachments/図.png'), desk_('訳.md')));
  rename('attachments/図.png', 'Desks/卒論/図/図.png');
  rename('Desks/卒論/訳.md', 'Library/訳.md');
  await settle();
  assert.equal(read(A), layout(desk_('図/図.png'), root_('Library/訳.md')));
});

test('a moved desk keeps its own file and the other desks follow', async () => {
  const own = layout(desk_('訳.md'), root_('Library/本/本.pdf'));
  write(A, own);
  write(B, layout(root_('Desks/卒論/訳.md'), desk_('b.md')));
  rename('Desks/卒論', 'Desks/別/論文');
  await settle();
  assert.equal(read('Desks/別/論文/.bookmap.json'), own);
  assert.equal(read(B), layout(desk_('論文/訳.md'), desk_('b.md')));
});

test('a desk inside a folder that leaves Desks follows', async () => {
  write('Desks/卒論/章/.bookmap.json', layout(root_('Desks/卒論/訳.md')));
  rename('Desks/卒論', '完成');
  await settle();
  assert.equal(read('完成/章/.bookmap.json'), layout(root_('完成/訳.md')));
});

test('a conflict copy keeps its cards when it moves to another desk', async () => {
  write('Desks/卒論/別の配置-1.bookmap.json', layout(desk_('訳.md'), root_('Desks/別/b.md')));
  rename('Desks/卒論/別の配置-1.bookmap.json', 'Desks/別/別の配置-1.bookmap.json');
  await settle();
  assert.equal(read('Desks/別/別の配置-1.bookmap.json'), layout(root_('Desks/卒論/訳.md'), root_('Desks/別/b.md')));
});

test('quick renames in a row are followed in order', async () => {
  for (const name of ['甲', '乙']) write(`Library/${name}.pdf`);
  write(A, layout(desk_('訳.md'), root_('Library/甲.pdf'), root_('Library/乙.pdf')));
  rename('Desks/卒論/訳.md', 'Desks/卒論/訳2.md');
  rename('Desks/卒論', 'Desks/論文');
  rename('Desks/論文/訳2.md', 'Desks/論文/訳3.md');
  rename('Desks/論文', 'Desks/完');
  // The two books exchange their names.
  rename('Library/甲.pdf', 'Library/仮.pdf');
  rename('Library/乙.pdf', 'Library/甲.pdf');
  rename('Library/仮.pdf', 'Library/乙.pdf');
  await settle();
  assert.equal(read('Desks/完/.bookmap.json'), layout(desk_('訳3.md'), root_('Library/乙.pdf'), root_('Library/甲.pdf')));
});

test('a rename during the update is followed too', async () => {
  write(A, layout(root_('Library/本/本.pdf'), desk_('訳.md')));
  rename('Library/本/本.pdf', 'Library/本/い.pdf');
  const first = settle();
  await new Promise(setImmediate);
  rename('Desks/卒論', 'Desks/論文');
  rename('Library/本/い.pdf', 'Library/本/ろ.pdf');
  await first;
  await settle();
  assert.equal(read('Desks/論文/.bookmap.json'), layout(root_('Library/本/ろ.pdf'), desk_('訳.md')));
  assert.deepEqual(notices, []);
});

test('a layout that Book Map saves during the update is kept', async (t) => {
  write(A, layout(root_('Library/本/本.pdf')));
  const saved = layout(root_('Library/本/本.pdf'), desk_('訳.md'));
  const writeFile = fs.writeFileSync;
  t.mock.method(fs, 'writeFileSync', (file, ...rest) => {
    writeFile(file, ...rest);
    if (String(file).endsWith('.tmp') && read(A) !== saved) writeFile(abs(A), saved);
  });
  rename('Library/本/本.pdf', 'Library/本/新.pdf');
  await settle();
  assert.equal(read(A), layout(root_('Library/本/新.pdf'), desk_('訳.md')));
});

test('Library cards in the older format get a base only when their file moves', async () => {
  const marked = { id: 'x', relative: '' };
  const old = (relative) => ({ id: null, relative });
  write('Library/c.pdf');
  write(A, layout(old('本/本.pdf'), old('c.pdf'), marked));
  rename('Library/本/本.pdf', 'Library/本/新.pdf');
  await settle();
  assert.equal(read(A), layout(root_('Library/本/新.pdf'), old('c.pdf'), marked));
});

test('names that are decomposed on the disk match and stay as they are', async () => {
  const nfd = 'ガイド'.normalize('NFD');
  write(`Library/${nfd}/a.pdf`);
  write(A, layout(root_(`Library/${nfd}/a.pdf`)));
  rename('Library/ガイド/a.pdf', 'Library/ガイド/b.pdf');
  await settle();
  assert.equal(read(A), layout(root_(`Library/${nfd}/b.pdf`)));
});

test('unsafe, unknown and unrelated files stay untouched', async (t) => {
  const outside = fs.mkdtempSync(path.join(os.tmpdir(), 'book-map-outside-'));
  t.after(() => fs.rmSync(outside, { recursive: true, force: true }));
  const wanted = layout(root_('Library/本/本.pdf'));
  fs.writeFileSync(path.join(outside, '.bookmap.json'), wanted);
  fs.symlinkSync(outside, abs('Desks/外'));
  fs.mkdirSync(abs('Desks/リンク'));
  fs.symlinkSync(path.join(outside, '.bookmap.json'), abs('Desks/リンク/.bookmap.json'));
  const files = {
    'Desks/壊/.bookmap.json': '{"cards": [',
    'Desks/形式/.bookmap.json': '{"cards": [{"source": {"base": "cloud", "relative": "本/本.pdf"}}]}',
    'Desks/危険/.bookmap.json': layout(
      desk_('../../Library/本/本.pdf'), root_('/Library/本/本.pdf'), root_('Desks/../Library/本/本.pdf'), desk_('')),
    'Desks/机.json': wanted,
    'Desks/.隠し/.bookmap.json': wanted,
    '.bookmap.json': wanted,
  };
  for (const [p, text] of Object.entries(files)) write(p, text);
  write('Desks/文字/.bookmap.json');
  fs.writeFileSync(abs('Desks/文字/.bookmap.json'), Buffer.from([0x22, 0xff, 0x22]));
  write(A, wanted);
  rename('Library/本', 'Library/新');
  await settle();
  rename('Library/新', 'Library/新2');
  await settle();
  for (const [p, text] of Object.entries(files)) assert.equal(read(p), text, p);
  assert.equal(fs.readFileSync(path.join(outside, '.bookmap.json'), 'utf8'), wanted);
  assert.ok(fs.lstatSync(abs('Desks/リンク/.bookmap.json')).isSymbolicLink());
  // One broken desk does not stop the others, and is reported once.
  assert.equal(read(A), layout(root_('Library/新2/本.pdf')));
  assert.equal(notices.length, 3);
  for (const name of ['壊', '形式', '文字']) assert.ok(notices.some((n) => n.includes(`Desks/${name}/`)), name);
});

test('a desk that cannot be written is reported and keeps its contents', async (t) => {
  const old = layout(root_('attachments/図.png'));
  write(A, old);
  write(B, old);
  t.mock.method(fs, 'renameSync', ((real) => (from, to) => {
    if (to === abs(A)) throw new Error('disk full');
    real(from, to);
  })(fs.renameSync));
  rename('attachments/図.png', 'attachments/絵.png');
  await settle();
  assert.equal(read(A), old);
  assert.equal(read(B), layout(root_('attachments/絵.png')));
  assert.equal(notices.length, 1);
  assert.ok(!fs.readdirSync(abs('Desks/卒論')).some((n) => n.endsWith('.tmp')));
});

test('a vault without Desks is quiet', async () => {
  fs.rmSync(abs('Desks'), { recursive: true });
  rename('attachments/図.png', 'attachments/絵.png');
  await settle();
  assert.deepEqual(notices, []);
});

const about = (id, writer) => `Desks/.bookmap/${id}/about-${writer}.json`;
const paths = (paths, rest) => JSON.stringify({ paths, ...rest }, null, 2);
/** The files that the plugin wrote for a notebook. */
const own = (id) => fs.readdirSync(abs(`Desks/.bookmap/${id}`))
  .filter((n) => n.startsWith('about-') && !['about-a.json', 'about-b.json'].includes(n));

test('the handwriting on a PDF follows its latest path in a file of its own', async () => {
  const a = paths({ 'Library/本/本.pdf': 3, 'Library/古い.pdf': 1 }, { layouts: ['x'] });
  const b = paths({ 'Library/古い.pdf': 2 });
  write(about('n1', 'a'), a);
  write(about('n1', 'b'), b);
  write(about('n2', 'a'), paths({ 'attachments/図.pdf': 1 }));
  write('Desks/.bookmap/layouts/x.json', '["1"]');
  rename('Library/本', 'Library/数学');
  await settle();
  const [file] = own('n1');
  assert.deepEqual(JSON.parse(read(`Desks/.bookmap/n1/${file}`)), { paths: { 'Library/数学/本.pdf': 4 } });
  rename('Library/数学/本.pdf', 'Library/数学/線形.pdf');
  await settle();
  assert.deepEqual(own('n1'), [file]);
  assert.deepEqual(JSON.parse(read(`Desks/.bookmap/n1/${file}`)).paths,
    { 'Library/数学/本.pdf': 4, 'Library/数学/線形.pdf': 5 });
  assert.deepEqual([read(about('n1', 'a')), read(about('n1', 'b'))], [a, b]);
  // The PDF left the old path before, and the other notebook did not move at all.
  write('Library/古い.pdf');
  rename('Library/古い.pdf', 'Library/新.pdf');
  await settle();
  assert.equal(Object.keys(JSON.parse(read(`Desks/.bookmap/n1/${file}`)).paths).length, 2);
  assert.deepEqual(own('n2'), []);
  assert.deepEqual(notices, []);
});

test('an unreadable notebook is reported and does not stop the others', async () => {
  write(about('n1', 'a'), '<<<<<<< HEAD');
  write(about('n2', 'a'), paths({ 'Library/本/本.pdf': 1 }));
  write(A, layout(root_('Library/本/本.pdf')));
  rename('Library/本/本.pdf', 'Library/本/新.pdf');
  await settle();
  assert.equal(read(about('n1', 'a')), '<<<<<<< HEAD');
  assert.equal(own('n2').length, 1);
  assert.equal(read(A), layout(root_('Library/本/新.pdf')));
  assert.equal(notices.length, 1);
  assert.ok(notices[0].includes('Desks/.bookmap/n1'));
});

test('every page run of a stack follows its PDF', async () => {
  const run = (source, first, last) => ({ source, at: 'a1', first, last, near: [[first, ['b2']]] });
  const stacks = (...runs) => JSON.stringify({
    cards: [{ stack: runs, top: 1, x: 1, y: 2 }, { source: desk_('図/a.png'), x: 3, y: 4, scroll: 0 }],
    cx: 0, cy: 0, zoom: 1, height: 770,
  }, null, 2);
  const book = root_('Library/本/本.pdf');
  write('Library/c.pdf');
  write(A, stacks(run(book, 0, 3), run(root_('Library/c.pdf'), 0, 0), run(book, 5, 9)));
  rename('Library/本/本.pdf', 'Desks/卒論/本.pdf');
  rename('Desks/卒論/図', 'Desks/卒論/画像');
  await settle();
  const moved = desk_('本.pdf');
  assert.equal(read(A), stacks(run(moved, 0, 3), run(root_('Library/c.pdf'), 0, 0), run(moved, 5, 9))
    .replace('図/a.png', '画像/a.png'));
  assert.deepEqual(notices, []);
});
