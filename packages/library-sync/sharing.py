"""Exchange immutable restic snapshots. Only local files and version vectors are mutable."""
from contextlib import contextmanager
import fcntl
from datetime import datetime
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from backup import environment
import selection
from storage import atomic, safe, sha, validate, digest, fingerprint

TAG = "library-share-v1"


def join(a, b):
    return {k: max(a.get(k, 0), b.get(k, 0)) for k in sorted(a.keys() | b.keys())}


def observe(values, previous, node):
    result = previous.copy()
    for key in previous.keys() | values.keys():
        value = values.get(key)
        old, clock = previous.get(key, [None, {}])
        if old != value:
            result[key] = [value, {**clock, node: clock.get(node, 0) + 1}]
    return result


def combine(local, remote):
    result = local.copy()
    conflicts = []
    for key, entry in remote.items():
        value, clock = entry
        old, ours = local.get(key, [None, {}])
        merged = join(clock, ours)
        if value == old:
            result[key] = [old, merged]
        elif merged == clock and clock != ours:
            result[key] = entry
        elif merged != ours or clock == ours:
            conflicts.append(key)
    return result, conflicts


def collect(root, stamps, keys):
    values, sources = {}, {}
    for key in keys:
        path = root / key
        stamp = fingerprint(path)
        previous = stamps.get(key)
        value = previous[1] if previous and previous[0] == stamp else digest(path)
        stamps[key] = [stamp, value]
        values[key] = value
        sources[value] = path
    return values, sources


def blob(cache, value):
    if not re.fullmatch("[a-f0-9]{64}", value):
        raise ValueError("資料の識別情報が不正です")
    data = (cache / value).read_bytes()
    if sha(data) != value:
        raise ValueError("転送した資料の内容が一致しません")
    return data


def merge_ink(node, peer, work, sources, local, remote, merged, conflicts):
    # Only one publisher should encode a merged PDF, since PDF file IDs vary.
    program = os.environ.get("LIBRARY_INK_MERGER")
    if not program or not peer or node > peer:
        return
    for key in conflicts.copy():
        left, ours = local[key]
        right, theirs = remote[key]
        if not left or not right or Path(key).suffix.lower() != ".pdf":
            continue
        original = sources[left].read_bytes()
        if sha(original) != left:
            raise ValueError("統合中に PDF が変更されました")
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            a, b, result = [Path(tmp) / f for f in ("a.pdf", "b.pdf", "result.pdf")]
            atomic(a, original)
            atomic(b, blob(work / "incoming", right))
            run = subprocess.run([program, a, b, result], timeout=180)
            if run.returncode:
                continue
            data = result.read_bytes()
        validate(data)
        clock = join(ours, theirs)
        clock[node] += 1
        atomic(work / "incoming" / sha(data), data, True)
        merged[key] = [sha(data), clock]
        conflicts.remove(key)


def apply(root, cache, current, merged):
    pending = []
    for key, (value, _) in sorted(merged.items()):
        path = safe(root, key)
        if str(path.relative_to(root)) != key:
            raise ValueError("同期するパスが不正です")
        old = current.get(key)
        if old == value:
            continue
        if value is None:
            pending.append(key)
            continue
        data = blob(cache, value)
        if path.suffix.lower() == ".pdf":
            validate(data)
        path.parent.mkdir(exist_ok=True, parents=True)
        if old is not None:
            before = path.read_bytes()
            if sha(before) != old:
                raise ValueError(f"同期中に変更されました  {path}")
            atomic(cache.parent / old, before, True)
        atomic(path, data, old is not None)
    return pending


@contextmanager
def locked(path):
    with path.open("a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        yield


def latest(rows):
    heads = {}
    for row in rows:
        host = row["hostname"]
        seq = int(next(t[4:] for t in row["tags"] if t.startswith("seq-")))
        if seq == heads.get(host, (0,))[0]:
            raise ValueError("同じPCから同じ番号の世代が複数保存されています")
        if seq > heads.get(host, (0,))[0]:
            heads[host] = (seq, row["id"])
    return heads


def status(root):
    state = root.parent / ("." + root.name + "-sync") / "state.json"
    if not state.exists():
        print("PC間の初回同期はまだ完了していません", flush=True)
        return
    data = json.loads(state.read_text())
    when = datetime.fromtimestamp(state.stat().st_mtime).strftime("%m/%d %H:%M")
    print(f"PC間の最終確認  {when}  保留 {len(data.get('pending', []))}件", flush=True)


def share(root):
    node = os.environ["LIBRARY_NODE"]
    if not re.fullmatch("[a-zA-Z0-9_-]+", node):
        raise ValueError("PCの識別名が不正です")
    env = environment(root, False)
    work = root.parent / ("." + root.name + "-sync")
    if work.is_symlink():
        raise ValueError("同期記録の保存先がリンクです")
    work.mkdir(mode=0o700, exist_ok=True)
    with locked(work / "lock"):
        exchange(root, work, node, env)


def exchange(root, work, node, env):
    def restic(*args, cwd=work):
        p = subprocess.run(["restic", *args], env=env, cwd=cwd, capture_output=True, timeout=900)
        if p.returncode:
            raise ConnectionError(f"PC間の同期を保留しました（restic {args[0]}）")
        return p.stdout

    state = work / "state.json"
    prior = json.loads(state.read_text()) if state.exists() else {}
    for name in ("incoming", "outgoing"):
        if (work / name).is_symlink():
            raise ValueError("同期用フォルダがリンクです")
    if prior and prior["node"] != node:
        raise ValueError("PCの識別名が変わりました")
    listing = None
    repo = env["RESTIC_REPOSITORY"]
    if repo.startswith("rclone:"):
        result = subprocess.run(["rclone", "lsf", "--files-only", repo[7:].rstrip("/") + "/snapshots"],
                                capture_output=True, timeout=90)
        if result.returncode:
            raise ConnectionError("Google Drive に接続できません")
        listing = sha(b"\n".join(sorted(result.stdout.splitlines())))
    if listing and listing == prior.get("listing"):
        rows = prior["rows"]
    else:
        rows = json.loads(restic("snapshots", "--json", "--tag", TAG))
    heads = latest(rows)
    if len(heads.keys() - {node}) > 1:
        raise ValueError("共有できるPCは2台までです")
    seq = heads.get(node, (0,))[0]
    if seq and not prior:
        raise ValueError("このPCの同期記録がありません。以前のPCの続きなら recover で復元してください。別のPCなら識別名を確認してください")
    remote = {}
    incoming = work / "incoming"
    incoming.mkdir(exist_ok=True)
    peer = None
    for peer in heads.keys() - {node}:
        version, snapshot = heads[peer]
        if version < prior.get("peer", 0):
            raise ValueError("共有先に前回の世代がありません")
        if (snapshot != prior.get("snapshot") or not (incoming / "manifest").is_file()
                or digest(incoming / "manifest") != prior.get("manifest")):
            restic("restore", snapshot, "--target", str(incoming), "--verify")
        remote = json.loads((incoming / "manifest").read_text())
        break
    else:
        version, snapshot = 0, None
    if version < prior.get("peer", 0) or seq < prior.get("seq", 0):
        raise ValueError("共有先の世代を確認できません")
    outgoing = work / "outgoing"
    outgoing.mkdir(exist_ok=True)
    stamps = prior.get("stamps", {})
    entries, released = prior.get("entries", {}), prior.get("released", {})
    # Leaving the selection transfers ownership. It is never a file deletion.
    # Without its clock, a path that returns would look older than the peer's stale copy.
    present = set(selection.files(root))
    candidates = present | entries.keys() | released.keys() | remote.keys()
    allowed = selection.selected(root, candidates)
    values, sources = collect(root, stamps, present & allowed)
    released = released | {k: clock for k, (_, clock) in entries.items() if k not in allowed}
    remote = {k: v for k, v in remote.items() if k in allowed}
    # The peer may remember more of our edits than a recovered or older state does.
    previous = {k: [None, {node: clock.get(node, 0)}] for k, (_, clock) in remote.items() if k in values}
    previous |= {k: [None, clock] for k, clock in released.items() if k in allowed}
    previous |= {k: v for k, v in entries.items() if k in allowed}
    local = observe(values, previous, node)
    merged, conflicts = combine(local, remote)
    merge_ink(node, peer, work, sources, local, remote, merged, conflicts)
    for key, clock in list(released.items()):
        if merged.get(key) == [None, clock]:
            # Another tool may have removed the file here, so neither delete nor restore it.
            del merged[key]
            if remote.get(key, [None])[0] and key not in conflicts:
                conflicts.append(key)
        elif key in merged:
            del released[key]
    if selection.selected(root, candidates) != allowed:
        raise ValueError("同期中に対象が変わりました")
    pending = apply(root, incoming, values, merged)
    for key in pending:
        merged[key] = local[key]
    after, sources = collect(root, stamps, selection.selected(root, selection.files(root)))
    if after != {k: v for k, (v, _) in merged.items() if v is not None}:
        raise ValueError("同期中に資料が変更されました。再確認します")
    published = prior.get("published", {})
    withdrawn = published.keys() - merged.keys()
    publish = merged != published and (merged != remote or withdrawn)
    if publish:
        for path in outgoing.iterdir():
            if path.name == "manifest":
                path.unlink()
            elif path.name not in sources:
                os.replace(path, work / path.name)
        for value, path in sources.items():
            dest = outgoing / value
            if not dest.exists():
                data = path.read_bytes()
                if sha(data) != value:
                    raise ValueError("保存中に資料が変更されました")
                atomic(dest, data)
        atomic(outgoing / "manifest", json.dumps(merged).encode())
    record = dict(node=node, peer=version, snapshot=snapshot, seq=seq,
                  manifest=digest(incoming / "manifest") if snapshot else None,
                  stamps={k: stamps[k] for k in after}, listing=listing, rows=rows,
                  pending=conflicts + pending, entries=merged, released=released, published=published)
    atomic(state, json.dumps(record).encode(), True)
    if publish:
        restic("backup", "--host", node, "--tag", TAG, "--tag", f"seq-{seq+1}", ".", cwd=outgoing)
        record.update(seq=seq+1, published=merged, listing=None)
        atomic(state, json.dumps(record).encode(), True)
    print(f"PC間の同期  {len(after)}件")
    if conflicts or pending:
        raise ValueError("変更または削除を確認してください  " + ", ".join(conflicts + pending))
