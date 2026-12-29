import ctypes
from dataclasses import asdict, dataclass
import hashlib
import json
import os
from pathlib import Path
import tempfile
from uuid import uuid4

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
    revision: str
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

    def add(self, path, doc):
        file = safe(self.shelf, path, leaf_link=True)
        if doc:
            remote = self.device.read(doc.id)
            self.device.check(doc)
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


def sync(root, cache, device, remove=False):
    session = Exchange(root, cache, device)
    docs = device.inventory()
    files = scan(root)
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
    for path in sorted(files.keys() | remote.keys()):
        session.add(path, remote.get(path))
    print(f"同期済み  {len(session.links)}件")


def raise_walk_error(error):
    raise error
