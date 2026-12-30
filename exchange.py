from collections import defaultdict
import ctypes
from dataclasses import asdict, dataclass
import hashlib
import json
import os
from pathlib import Path
import tempfile
from uuid import uuid4

from device import Document
import inkstate


def move(source, target):
    # Linux RENAME_NOREPLACE also protects against files created outside our lock.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    if rename(-100, os.fsencode(source), -100, os.fsencode(target), 1):
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), str(target))


def sha(data):
    return hashlib.sha256(data).hexdigest()


def atomic(path, data, replace=False):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    try:
        (os.replace if replace else move)(f.name, path)
    finally:
        Path(f.name).unlink(missing_ok=True)


def safe(root, path, *, leaf_link=False):
    path = Path(path)
    if not path.parts or path.is_absolute() or any(p.startswith(".") for p in path.parts):
        raise ValueError(f"同期できないパス  {path}")
    target = root
    for part in path.parts:
        target /= part
        if target.is_symlink() and not (leaf_link and target == root / path):
            raise ValueError(f"リンクを経由するパス  {path}")
    return target


def inode(path):
    info = path.lstat()
    return [info.st_dev, info.st_ino]


def original(file):
    target = file.resolve(strict=True)
    if not target.is_file() or target.suffix.lower() != ".pdf":
        raise ValueError(f"PDF を参照していません  {file}")
    return target


@dataclass
class Link:
    path: str
    revision: str | None
    base: str
    stamp: list[int]
    target: str | None
    remote_hash: str | None = None
    document: str | None = None


class Exchange:
    def __init__(self, shelf, cache, device):
        self.device = device
        self.shelf = shelf
        self.cache = cache
        self.record = cache / "state.json"
        self.links = {}
        if self.record.exists():
            state = json.loads(self.record.read_text())
            if state["device"] != device.identity or state["directory"] != str(shelf):
                raise ValueError("前回の端末または同期フォルダと一致しません")
            self.links = {key: Link(**v) for key, v in state["links"].items()}
            if self.links and not shelf.is_dir():
                raise ValueError("同期フォルダがありません")
        shelf.mkdir(parents=True, exist_ok=True)
        if not self.record.exists():
            self.save()

    def save(self):
        state = {"device": self.device.identity, "directory": str(self.shelf),
                 "links": {k: asdict(v) for k, v in self.links.items()}}
        atomic(self.record, json.dumps(state).encode(), True)

    def remember(self, doc, local, remote):
        file = safe(self.shelf, doc.path, leaf_link=True)
        target = original(file)
        if target.read_bytes() != local:
            raise ValueError("同期中に PC の PDF が変更されました")
        self.device.check(doc)
        self.links[doc.id] = Link(str(doc.path), doc.revision, sha(local),
                                  inode(file), str(target) if file.is_symlink() else None,
                                  sha(remote), inkstate.identity(local))
        self.save()

    def reconcile(self, file, target, doc, local, remote, document=None):
        def write(side, expected, data):
            nonlocal doc, local, remote
            self.device.check(doc)
            if original(file) != target or target.read_bytes() != local:
                raise ValueError("同期中に PC の PDF が変更されました")
            if side:
                if self.device.read(doc.id) != expected:
                    raise ValueError("同期中に端末の PDF が変更されました")
                doc = self.device.write(doc.id, doc.path, data)
                remote = data
            else:
                if expected != local:
                    raise ValueError("同期中に PC の PDF が変更されました")
                atomic(target, data, True)
                local = data

        if document is None:
            # An interrupted first registration can leave only one copy tagged.
            pending = self.cache / ("init-" + sha(doc.id.encode()) + ".json")
            if local == remote and inkstate.identity(local) is None:
                data = inkstate.initialize(local)
                atomic(pending, json.dumps([sha(local), sha(data)]).encode(), True)
                write(0, local, data)
            if pending.exists():
                if json.loads(pending.read_text()) == [sha(remote), sha(local)]:
                    write(1, remote, local)
                pending.unlink()
            if not inkstate.identity(local) or not inkstate.identity(remote):
                raise ValueError("同じ場所に同期元を確認できない PDF があります")
        inkstate.exchange(local, remote, write, document)
        return doc, local, remote

    def identify(self, docs, files):
        known = defaultdict(list)
        current = defaultdict(list)
        ids = {}
        for key, link in self.links.items():
            if link.document:
                known[link.document].append(key)
        for key, doc in docs.items():
            link = self.links.get(key)
            if link and link.document and link.revision == doc.revision:
                document = link.document
            else:
                document = inkstate.identity(self.device.read(key))
                self.device.check(doc)
                if link and link.document and document != link.document:
                    raise ValueError(f"端末の文書 ID が変わりました  {doc.path}")
            if document:
                ids[key] = document
                current[document].append(key)

        copies = {}
        for document, keys in current.items():
            previous = known[document]
            if len(keys) > 1:
                if len(previous) != 1 or previous[0] not in keys:
                    paths = "、".join(str(docs[k].path) for k in keys)
                    raise ValueError(f"複製元を特定できません  {paths}")
                for key in keys:
                    if key == previous[0]:
                        continue
                    if key in self.links or docs[key].path in files:
                        raise ValueError(f"複製先に既存の資料があります  {docs[key].path}")
                    if Path(self.links[previous[0]].path) not in files:
                        raise ValueError("複製元の移動または削除を先に解決してください")
                    copies[key] = previous[0]
            elif previous and keys[0] not in previous:
                if len(previous) != 1 or keys[0] in self.links:
                    raise ValueError("再送信された文書を特定できません")
                link = self.links[previous[0]]
                if Path(link.path) not in files:
                    raise ValueError(f"再送信された文書の照合を保留します  {link.path}")
                # A revision belongs to one device entry only.
                link.revision = None
                self.links[keys[0]] = self.links.pop(previous[0])
        return ids, copies

    def add(self, path, doc, document, source, candidate):
        file = safe(self.shelf, path, leaf_link=True)
        if doc:
            remote = self.device.read(doc.id)
            self.device.check(doc)
            if inkstate.identity(remote) != document:
                raise ValueError(f"同期中に文書 ID が変わりました  {path}")
            if source:
                if os.path.lexists(file):
                    raise ValueError(f"複製先に既存の資料があります  {path}")
                data = inkstate.fork(remote, document)
                link = self.links[source]
                self.device.check(Document(source, Path(link.path), link.revision))
                self.device.check(doc)
                doc = self.device.write(doc.id, path, data)
                remote = data
            if candidate:
                if candidate.resolve(strict=True) != candidate or inkstate.identity(candidate.read_bytes()) != document:
                    raise ValueError(f"リンク先の文書 ID が変わりました  {candidate}")
                file.parent.mkdir(parents=True, exist_ok=True)
                file.symlink_to(os.path.relpath(candidate, file.parent))
            if os.path.lexists(file):
                target = original(file)
                doc, local, remote = self.reconcile(file, target, doc, target.read_bytes(), remote)
            else:
                local = inkstate.checkpoint(remote)
                if local != remote:
                    self.device.check(doc)
                    doc = self.device.write(doc.id, path, local)
                    remote = local
                file.parent.mkdir(parents=True, exist_ok=True)
                atomic(file, local)
        else:
            target = original(file)
            raw = target.read_bytes()
            if inkstate.identity(raw) != document:
                raise ValueError(f"同期中に文書 ID が変わりました  {path}")
            local = inkstate.checkpoint(raw)
            if original(file) != target or target.read_bytes() != raw:
                raise ValueError("同期中に PC の PDF が変更されました")
            if local != raw:
                atomic(target, local, True)
            remote = local
            doc = self.device.create(path, remote)
        self.remember(doc, local, remote)

    def update(self, key, link, doc, path, remove):
        old = Path(link.path)
        if not path:
            if doc:
                if not remove:
                    raise ValueError("端末からの削除を保留しています")
                if doc.path != old or sha(self.device.read(key)) != (link.remote_hash or link.base):
                    raise ValueError("削除と編集が競合しています")
                if os.path.lexists(self.shelf / old):
                    raise ValueError("削除の確認中に PC の PDF が復元されました")
                self.device.remove(doc)
            del self.links[key]
            self.save()
            return
        file = safe(self.shelf, path, leaf_link=True)
        target = original(file)
        local = target.read_bytes()
        if (str(target) if file.is_symlink() else None) != link.target:
            # A downloaded note may be moved into a library and linked back.
            if not (doc and path == old and link.target is None and file.is_symlink()
                    and sha(local) == link.base):
                raise ValueError("リンク先が変わりました")
        if not doc:
            if path != old or sha(local) != link.base:
                raise ValueError("削除と編集が競合しています")
            if file.is_symlink():
                if original(file) != target:
                    raise ValueError("リンク先が変わりました")
                file.unlink()
            else:
                # 端末で消しても手元の最後の一部を失わない。
                archive = self.cache / "removed" / str(uuid4())
                archive.mkdir(parents=True)
                atomic(archive / file.name, local)
                if file.read_bytes() != local:
                    raise ValueError("退避中に PC の PDF が変更されました")
                file.unlink()
            del self.links[key]
            self.save()
            return

        if path != old and doc.path != old and path != doc.path:
            raise ValueError("改名または移動が競合しています")
        new = path if path != old else doc.path
        dest = safe(self.shelf, new, leaf_link=True)
        if dest != file and os.path.lexists(dest):
            raise ValueError("移動先に別の資料があります")
        if (link.document and path == old == doc.path and doc.revision == link.revision
                and sha(local) == link.base and inode(file) == link.stamp):
            return
        remote = self.device.read(key)
        doc, local, remote = self.reconcile(file, target, doc, local, remote, link.document)
        self.device.check(doc)
        if doc.path != new:
            doc = self.device.rename(doc, new)
        if original(file) != target or target.read_bytes() != local:
            raise ValueError("同期中に PC の PDF が変更されました")
        if dest != file:
            dest.parent.mkdir(parents=True, exist_ok=True)
            if file.is_symlink():
                dest.symlink_to(os.path.relpath(target, dest.parent))
                file.unlink()
            else:
                move(file, dest)
        self.remember(doc, local, remote)


def scan(root):
    files = {}
    targets = set()
    for here, dirs, names in root.walk(on_error=raise_walk_error):
        dirs[:] = [d for d in dirs if not d.startswith(".")]
        for d in dirs:
            safe(root, (here / d).relative_to(root))
        for name in names:
            if name.startswith(".") or not name.lower().endswith(".pdf"):
                continue
            file = here / name
            target = original(file)
            if target in targets or (file.is_symlink() and target.is_relative_to(root)):
                raise ValueError(f"同じ資料を複数配置できません  {file}")
            targets.add(target)
            files[file.relative_to(root)] = inode(file)
    return files


def find_sources(roots, wanted, shelf, cache):
    result = {}
    if not wanted:
        return result
    for root in roots:
        root = root.resolve(strict=True)
        if not root.is_dir() or any(root.is_relative_to(p) or p.is_relative_to(root)
                                    for p in (shelf, cache)):
            raise ValueError(f"原本の検索先を確認してください  {root}")
        for here, dirs, names in root.walk(on_error=raise_walk_error):
            dirs[:] = [d for d in dirs if not d.startswith(".")]
            for name in names:
                path = here / name
                if name.startswith(".") or path.suffix.lower() != ".pdf" or path.is_symlink():
                    continue
                if not path.is_file():
                    continue
                document = inkstate.file_identity(path)
                if document in wanted:
                    if document in result and result[document] != path:
                        raise ValueError(f"原本の候補が複数あります  {result[document]}、{path}")
                    result[document] = path
    return result


def sync(root, cache, device, remove=False, link_roots=()):
    session = Exchange(root, cache, device)
    docs = device.inventory()
    files = scan(root)
    ids, copies = session.identify(docs, files)
    wanted = {ids[k] for k, doc in docs.items()
              if k in ids and k not in session.links and k not in copies and doc.path not in files}
    sources = find_sources(link_roots, wanted, root, cache)
    errors = []
    reserved = {Path(v.path) for v in session.links.values()}
    remote_paths = {doc.path: doc.id for doc in docs.values()}
    for key, link in list(session.links.items()):
        old = Path(link.path)
        doc = docs.pop(key, None)
        matches = [p for p, stamp in files.items() if stamp == link.stamp]
        path = old if old in files else None
        if not path and len(matches) == 1 and matches[0] not in reserved:
            path = matches[0]
        if path:
            del files[path]
        try:
            if matches and matches != [path]:
                raise ValueError("移動先を特定できません")
            if not path and files.keys() - reserved:
                raise ValueError("移動と削除を区別できません")
            if not doc and old in remote_paths:
                raise ValueError("端末の文書 ID が変わりました")
            if path and path != old and remote_paths.get(path, key) != key:
                raise ValueError("端末の移動先が使用中です")
            session.update(key, link, doc, path, remove)
        except (ValueError, KeyError, OSError) as error:
            errors.append(f"{old}  {error}")
    if errors:
        raise ValueError("\n".join(errors))
    remote = {doc.path: doc for doc in docs.values()}
    occupied = {link.document: link.path for link in session.links.values() if link.document}
    additions = {}
    for path in sorted(files.keys() | remote.keys()):
        doc = remote.get(path)
        source = copies.get(doc.id) if doc else None
        document = ids.get(doc.id) if doc else inkstate.file_identity(original(root / path))
        if document and not source:
            if document in occupied:
                raise ValueError(f"同じ文書 ID の資料があります  {occupied[document]}、{path}")
            occupied[document] = path
        additions[path] = (doc, document, source, sources.get(document))
    for path, args in additions.items():
        session.add(path, *args)
    print(f"同期済み  {len(session.links)}件")


def raise_walk_error(error):
    raise error
