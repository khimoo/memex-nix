const { Notice, Plugin, normalizePath } = require('obsidian');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');

const DESKS = 'Desks';
const ENDING = '.bookmap.json';
// The handwriting on PDFs. Each PC writes its own files there (packages/book-map/src/notebook.rs).
const NOTEBOOKS = `${DESKS}/.bookmap`;
const QUIET_MS = 300;

// The path rules of Book Map (packages/book-map/src/desk.rs): it opens no hidden names.
const visible = (p) => p.split('/').every((name) => name && !name.startsWith('.'));
const under = (folder, p) => p === folder || p.startsWith(`${folder}/`);
const move = (p, from, to) => (under(from, p) ? to + p.slice(from.length) : p);
const after = (renames, p) => renames.reduce((q, r) => move(q, r.from, r.to), p);
const before = (renames, p) => renames.reduceRight((q, r) => move(q, r.to, r.from), p);

class InvalidDesk extends Error {}

/** What a card shows: one file, or the pages of a stack, which can come from several PDFs. */
const parts = (card) => card?.stack ?? [card];

function parse(bytes) {
  let layout;
  try {
    const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    // Raw numbers keep positions such as `0.0` as Book Map wrote them.
    layout = JSON.parse(text, (_, value, { source }) =>
      typeof value === 'number' ? JSON.rawJSON(source) : value);
  } catch {
    throw new InvalidDesk('JSON を読めません');
  }
  const known = (part) => typeof part?.source?.relative === 'string'
    && [undefined, null, 'desk', 'root'].includes(part.source.base);
  const readable = (card) => Array.isArray(parts(card)) && parts(card).every(known);
  if (!Array.isArray(layout?.cards) || !layout.cards.every(readable)) {
    throw new InvalidDesk('机の形式が違います');
  }
  return layout;
}

/** Returns the new contents of the desk `file`, or null if its cards still point to their files. */
function follow(bytes, file, renames, realPath) {
  const layout = parse(bytes);
  const folder = path.dirname(file);
  // A conflict copy can move without its folder.
  const oldFolder = path.dirname(before(renames, file));
  let changed = false;
  for (const part of layout.cards.flatMap(parts)) {
    const { base, id, relative } = part.source;
    // Book Map finds a book with an id by its marker file, not by its path.
    if ((base == null && id != null) || !visible(relative)) continue;
    const from = (desk) =>
      normalizePath(path.posix.join({ desk, root: '' }[base] ?? 'Library', relative));
    const target = after(renames, from(oldFolder));
    if (target === from(folder) || !visible(target)) continue;
    part.source = under(folder, target)
      ? { base: 'desk', id: null, relative: path.posix.relative(realPath(folder), realPath(target)) }
      : { base: 'root', id: null, relative: realPath(target) };
    changed = true;
  }
  return changed ? Buffer.from(JSON.stringify(layout, null, 2)) : null;
}

/** Parses the paths where one writer saw a PDF, each with a number. */
function parsePaths(bytes) {
  let about;
  try {
    about = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
  } catch {
    throw new InvalidDesk('JSON を読めません');
  }
  if (!Object.values(about?.paths ?? [null]).every(Number.isSafeInteger)) {
    throw new InvalidDesk('手書きの記録の形式が違います');
  }
  return about;
}

/** Replaces `file` in one step. Returns false if it no longer holds `expected`, or null for no file. */
function replace(file, expected, bytes) {
  const tmp = path.join(path.dirname(file), `.bookmap-${crypto.randomUUID()}.tmp`);
  try {
    const mode = expected ? fs.statSync(file).mode : undefined;
    fs.writeFileSync(tmp, bytes, { flag: 'wx', flush: true, mode });
    if (expected ? !fs.readFileSync(file).equals(expected) : fs.existsSync(file)) return false;
    fs.renameSync(tmp, file);
    return true;
  } finally {
    fs.rmSync(tmp, { force: true });
  }
}

module.exports = class BookMapLinks extends Plugin {
  pending = [];
  running = Promise.resolve();
  reported = new Set();

  onload() {
    this.registerEvent(this.app.vault.on('rename', (file, from) => this.renamed(from, file.path)));
    this.registerEvent(this.app.workspace.on('quit', (tasks) => tasks.addPromise(this.flush())));
  }

  onunload() {
    void this.flush();
  }

  renamed(from, to) {
    // Obsidian reports a folder first and then everything in it.
    const last = this.pending.at(-1);
    if (!last || from === last.from || move(from, last.from, last.to) !== to) {
      this.pending.push({ from, to });
    }
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.flush(), QUIET_MS);
  }

  flush() {
    window.clearTimeout(this.timer);
    this.running = this.running.then(() => this.update()).catch((e) => this.report(DESKS, e));
    return this.running;
  }

  async update() {
    for (let missing = 0; this.pending.length; ) {
      const count = this.pending.length;
      const files = await this.findDesks(this.pending);
      // The desks can move during the search. Nothing below waits, so no event can come between.
      if (count !== this.pending.length) continue;
      if (!files.every((file) => fs.existsSync(this.full(file))) && ++missing < 3) continue;
      const renames = this.pending;
      this.pending = [];
      const attempt = (file, f) => {
        try {
          f();
        } catch (e) {
          this.report(file, e);
        }
      };
      for (const file of files) attempt(file, () => this.updateDesk(file, renames));
      attempt(NOTEBOOKS, () => {
        if (!fs.existsSync(this.full(NOTEBOOKS))) return;
        for (const notebook of fs.readdirSync(this.full(NOTEBOOKS))) {
          const folder = `${NOTEBOOKS}/${notebook}`;
          attempt(folder, () => this.updateNotebook(folder, renames));
        }
      });
    }
  }

  /** Notes the new path of the PDF that a notebook belongs to. */
  updateNotebook(folder, renames) {
    const names = fs.readdirSync(this.full(folder)).filter((name) => /^about-.*\.json$/.test(name));
    const files = new Map(names.map((name) => [name, fs.readFileSync(this.full(`${folder}/${name}`))]));
    const paths = [...files.values()].flatMap((bytes) => Object.entries(parsePaths(bytes).paths));
    // Book Map takes the path with the highest number, too, and then the last one.
    const [from, count] = paths.reduce((a, b) => (b[1] > a[1] || (b[1] === a[1] && b[0] > a[0]) ? b : a), ['', 0]);
    const target = after(renames, normalizePath(from));
    if (!from || target === normalizePath(from) || !visible(target)) return;
    const own = `about-${this.writer()}.json`;
    const before = files.get(own) ?? null;
    const about = before ? parsePaths(before) : { paths: {} };
    about.paths[this.realPath(target)] = count + 1;
    const bytes = Buffer.from(JSON.stringify(about, null, 2));
    if (!replace(this.full(`${folder}/${own}`), before, bytes)) {
      throw new Error('ほかのアプリが手書きの記録を書き換えています');
    }
  }

  /** The name of this PC and Vault, so that no other PC writes the same file. */
  writer() {
    let machine = os.hostname();
    try {
      machine = fs.readFileSync('/etc/machine-id', 'utf8').trim();
    } catch {
      // Not every system has one.
    }
    const name = `${machine}\n${this.full('')}\nobsidian`;
    return crypto.createHash('sha256').update(name).digest('hex').slice(0, 16);
  }

  updateDesk(file, renames) {
    for (let attempt = 0; attempt < 3; attempt++) {
      const bytes = fs.readFileSync(this.full(file));
      const next = follow(bytes, normalizePath(file), renames, (p) => this.realPath(p));
      if (!next || replace(this.full(file), bytes, next)) return;
    }
    throw new Error('ほかのアプリが配置を書き換えています');
  }

  /** The desk files in Desks and in what the renames took out of it. Symbolic links are not followed. */
  async findDesks(renames) {
    const found = new Set();
    const visit = async (rel, entry) => {
      if (entry.isFile() && rel.endsWith(ENDING) && rel.includes('/')) found.add(rel);
      if (!entry.isDirectory() || !visible(rel)) return;
      const entries = await fs.promises.readdir(this.full(rel), { withFileTypes: true });
      for (const child of entries) await attempt(`${rel}/${child.name}`, child);
    };
    const attempt = async (rel, entry) => {
      try {
        await visit(rel, entry ?? (await this.unlinked(rel)));
      } catch (e) {
        if (e.code !== 'ENOENT') this.report(rel, e);
      }
    };
    const left = renames.flatMap(({ from }, i) =>
      under(DESKS, from) ? [after(renames.slice(i), from)] : []);
    for (const root of new Set([DESKS, ...left])) await attempt(this.realPath(root));
    return [...found];
  }

  async unlinked(rel) {
    const base = await fs.promises.realpath(this.full(''));
    const real = await fs.promises.realpath(this.full(rel));
    if (real !== path.join(base, rel)) throw Object.assign(new Error(), { code: 'ENOENT' });
    return fs.promises.lstat(real);
  }

  /** Obsidian normalizes Unicode in its paths. Book Map needs the name on the disk. */
  realPath(p) {
    const { adapter } = this.app.vault;
    return path.relative(adapter.getBasePath(), adapter.getFullPath(p));
  }

  full(rel) {
    return path.join(this.app.vault.adapter.getBasePath(), rel);
  }

  report(file, error) {
    console.error('Book Map Links', file, error);
    // A broken desk stays broken, so one message for each session is enough.
    if (error instanceof InvalidDesk) {
      if (this.reported.has(file)) return;
      this.reported.add(file);
    }
    new Notice(`Book Map の記録を更新できませんでした: ${file}\n${error.message}`, 0);
  }
};
