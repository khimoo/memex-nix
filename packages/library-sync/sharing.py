"""Exchange immutable restic snapshots. Only local files and version vectors are mutable."""
from collections import Counter
from contextlib import contextmanager
import fcntl
from datetime import datetime
from itertools import batched
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from backup import environment
import selection
from storage import (aside, atomic, digest, discard, fingerprint, holds, move, overwrite, safe, sha,
                     validate)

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


def suspicious(lost, tracked):
    sizes = Counter(map(selection.group, tracked))
    return any(n >= 10 or 2 * n > sizes[name] for name, n in Counter(map(selection.group, lost)).items())


def acquainted(node, peer, entries, remote):
    """Whether either PC has already taken in a version from the other."""
    return (any(peer in clock for _, clock in entries.values())
            or any(node in clock for _, clock in remote.values()))


def differences(values, theirs):
    for key in sorted(values.keys() | theirs.keys()):
        if values.get(key) != theirs.get(key):
            yield ("  相手だけ  " if key not in values else
                   "  このPCだけ  " if key not in theirs else "  内容が違う  ") + key


def confirmed(entries, marks):
    """Older clients share deletions without a mark. A mark counts only for the exact deletion it names."""
    return {key for key, clock in marks.items() if entries.get(key) == [None, clock]}


def secure(restic, work, values):
    """Restore old versions from the repository and keep the copies that match."""
    kept = set()
    for chunk in batched(sorted(values), 1000):
        wanted, places = set(chunk), {}
        for hit in json.loads(restic("find", "--no-lock", "--json", "--tag", TAG, *chunk)):
            found = wanted & {match["path"].removeprefix("/") for match in hit["matches"]}
            wanted -= found
            if found:
                places[hit["snapshot"]] = found
        for snapshot, names in places.items():
            with tempfile.TemporaryDirectory(dir=work) as tmp:
                try:
                    restic("restore", snapshot, "--no-lock", "--target", tmp,
                           *(arg for name in sorted(names) for arg in ("--include", "/" + name)))
                except ConnectionError:
                    pass  # The digest decides, since one damaged file fails the whole command.
                for name in names:
                    copy = Path(tmp) / name
                    if copy.exists() and holds(copy, name):
                        os.replace(copy, work / name)
                        kept.add(name)
    return kept


def resume(root, journal, entries, marks):
    """Finish or undo the deletions of a run that stopped before saving its state."""
    entries, marks, done = entries.copy(), marks.copy(), {}
    for key, (before, after) in read(journal, {}).items():
        path = safe(root, key)
        held = aside(path)
        if os.path.lexists(held):
            if os.path.lexists(path):
                raise ValueError(f"中断した削除の退避ファイルと新しいファイルがあります  {held}  {path}")
            move(held, path)
        elif not os.path.lexists(path) and entries.get(key) == before:
            entries[key], marks[key] = after, after[1]
            done[key] = [before, after]
    return entries, marks, done


def read(path, default):
    return json.loads(path.read_text()) if path.exists() else default


def apply(root, cache, current, merged, deletable=frozenset()):
    pending, writes, deletes = [], [], []
    for key, (value, _) in sorted(merged.items()):
        path = safe(root, key)
        if str(path.relative_to(root)) != key:
            raise ValueError("同期するパスが不正です")
        old = current.get(key)
        if old == value:
            continue
        if value is None:
            if key in deletable:
                deletes.append((path, old))
            else:
                pending.append(key)
            continue
        data = blob(cache, value)
        if path.suffix.lower() == ".pdf":
            validate(data)
        writes.append((path, old, value))
    # A file can become a folder of the same name, or the reverse, so deletions go first.
    for path, old in deletes:
        discard(path, old)
        print(f"削除を反映しました  {path.relative_to(root)}")
    for path, old, value in writes:
        data = blob(cache, value)
        if old is None:
            if path.is_dir():
                path.rmdir()
            path.parent.mkdir(exist_ok=True, parents=True)
            atomic(path, data)
        else:
            before = path.read_bytes()
            if sha(before) != old:
                raise ValueError(f"同期中に変更されました  {path}")
            atomic(cache.parent / old, before, True)
            overwrite(path, data, old)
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


def workspace(root):
    work = root.parent / ("." + root.name + "-sync")
    if work.is_symlink():
        raise ValueError("同期記録の保存先がリンクです")
    return work


def status(root):
    work = workspace(root)
    state = work / "state.json"
    if not state.exists():
        print("PC間の初回同期はまだ完了していません", flush=True)
        return
    data = json.loads(state.read_text())
    if "entries" not in data:
        print("PC間の初回同期の途中です。もう一度 sync を実行してください", flush=True)
        return
    when = datetime.fromtimestamp(state.stat().st_mtime).strftime("%m/%d %H:%M")
    pending = data.get("pending", [])
    held = read(work / "held.json", [])
    print(f"PC間の最終確認  {when}  保留 {len(set(pending).union(held))}件", flush=True)
    for key in pending:
        print(f"  保留  {key}")
    for key in held:
        print(f"  削除の確認待ち  {key}")


def share(root, confirm=False, merge=False):
    node = os.environ["LIBRARY_NODE"]
    if not re.fullmatch("[a-zA-Z0-9_-]+", node):
        raise ValueError("PCの識別名が不正です")
    env = environment(root, False)
    work = workspace(root)
    work.mkdir(mode=0o700, exist_ok=True)
    with locked(work / "lock"):
        exchange(root, work, node, env, confirm, merge)


def exchange(root, work, node, env, confirm, merge):
    def restic(*args, cwd=work):
        p = subprocess.run(["restic", *args], env=env, cwd=cwd, capture_output=True, timeout=900)
        if p.returncode:
            raise ConnectionError(f"PC間の同期を保留しました（restic {args[0]}）")
        return p.stdout

    state, journal, held = [work / name for name in ("state.json", "applying.json", "held.json")]
    prior = read(state, {})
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
        remote_marks = confirmed(remote, read(incoming / "deletions", {}))
        break
    else:
        version, snapshot, remote_marks = 0, None, set()
    if version < prior.get("peer", 0) or seq < prior.get("seq", 0):
        raise ValueError("共有先の世代を確認できません")
    outgoing = work / "outgoing"
    outgoing.mkdir(exist_ok=True)
    stamps = prior.get("stamps", {})
    released = prior.get("released", {})
    entries, marks, resumed = resume(root, journal, prior.get("entries", {}), prior.get("deletions", {}))
    # Leaving the selection transfers ownership. It is never a file deletion.
    # Without its clock, a path that returns would look older than the peer's stale copy.
    present = set(selection.files(root))
    candidates = present | entries.keys() | released.keys() | remote.keys()
    allowed = selection.selected(root, candidates)
    values, sources = collect(root, stamps, present & allowed)
    released = released | {k: clock for k, (_, clock) in entries.items() if k not in allowed}
    met = prior.get("peer") or not peer or acquainted(node, peer, entries, remote)
    remote = {k: v for k, v in remote.items() if k in allowed}
    if not met:
        theirs = {k: value for k, (value, _) in remote.items() if value is not None}
        if values and theirs and values != theirs and not merge:
            raise ValueError("相手のPCとの初回同期で資料に差があるため、何も変更せずに保留しました。"
                             "残す内容に揃えるか、sync --confirm-merge で両方の資料を合わせてください\n"
                             + "\n".join(differences(values, theirs)))
        # A run that stops halfway leaves a partial copy, which must not count as a difference.
        prior = (prior or {"deletions": {}}) | {"node": node, "peer": version}
        atomic(state, json.dumps(prior).encode(), True)
    # The peer may remember more of our edits than a recovered or older state does.
    previous = {k: [None, {node: clock.get(node, 0)}] for k, (_, clock) in remote.items() if k in values}
    previous |= {k: [None, clock] for k, clock in released.items() if k in allowed}
    previous |= {k: v for k, v in entries.items() if k in allowed}
    local = observe(values, previous, node)
    # Without this field an older client wrote the state, and a missing file may predate shared deletions.
    legacy = bool(prior) and "deletions" not in prior
    reported = set(read(held, [])) if confirm else set()
    tracked = {k for k, (value, _) in previous.items() if value is not None}
    lost = tracked - values.keys()
    kept_elsewhere = set(values.values())
    unexplained = {k for k in lost - reported if remote.get(k, [True])[0] is not None
                   and previous[k][0] not in kept_elsewhere}
    if suspicious(unexplained, tracked):
        atomic(held, json.dumps(sorted(lost)).encode(), True)
        raise ValueError(f"{len(unexplained)}件の資料が見つからないため、同期を保留しました。"
                         "フォルダの接続を確認してください。意図した削除なら status で一覧を確認し、"
                         "sync --confirm-deletions を実行してください")
    # A socket or another special file took the path, so this is not a plain deletion.
    gone = {k for k in lost if not os.path.lexists(root / k) or (root / k).is_dir()}
    local_marks = confirmed(local, marks) | (gone & reported if legacy else gone)
    for key in reported & entries.keys() & local.keys() - lost - local_marks:
        value, clock = local[key]
        if value is None:
            local[key] = [None, {**clock, node: clock.get(node, 0) + 1}]
            local_marks.add(key)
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
    deletable = {k for k, (value, _) in merged.items() if value is None and k in values and k in remote_marks}
    if deletable:
        secured = secure(restic, work, {values[k] for k in deletable})
        for key in sorted(k for k in deletable if values[k] not in secured):
            print(f"旧版を restic から復元できないため、削除を保留しました  {key}")
            deletable.remove(key)
    if selection.selected(root, candidates) != allowed:
        raise ValueError("同期中に対象が変わりました")
    if deletable:
        resumed |= {k: [local[k], merged[k]] for k in deletable}
        atomic(journal, json.dumps(resumed).encode(), True)
    pending = apply(root, incoming, values, merged, deletable)
    for key in pending:
        merged[key] = local[key]
    after, sources = collect(root, stamps, selection.selected(root, selection.files(root)))
    if after != {k: v for k, (v, _) in merged.items() if v is not None}:
        raise ValueError("同期中に資料が変更されました。再確認します")
    deletions = {k: clock for k, (value, clock) in merged.items()
                 if value is None and k in local_marks | remote_marks}
    published = prior.get("published", {})
    withdrawn = published.keys() - merged.keys()
    publish = merged != published and (merged != remote or withdrawn)
    if publish:
        for path in outgoing.iterdir():
            if path.name in ("manifest", "deletions"):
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
        # A separate file, since older clients reject any other shape of manifest entry.
        atomic(outgoing / "deletions", json.dumps(deletions).encode())
        atomic(outgoing / "manifest", json.dumps(merged).encode())
    record = dict(node=node, peer=version, snapshot=snapshot, seq=seq,
                  manifest=digest(incoming / "manifest") if snapshot else None,
                  stamps={k: stamps[k] for k in after}, listing=listing, rows=rows,
                  pending=conflicts + pending, entries=merged, released=released, published=published,
                  deletions=deletions)
    atomic(state, json.dumps(record).encode(), True)
    journal.unlink(missing_ok=True)
    unmarked = sorted(k for k, (value, _) in merged.items() if value is None and k not in deletions
                      and k not in conflicts and remote.get(k, [None])[0] is not None)
    atomic(held, json.dumps(unmarked).encode(), True)
    if publish:
        restic("backup", "--host", node, "--tag", TAG, "--tag", f"seq-{seq+1}", ".", cwd=outgoing)
        record.update(seq=seq+1, published=merged, listing=None)
        atomic(state, json.dumps(record).encode(), True)
    print(f"PC間の同期  {len(after)}件")
    if conflicts or pending:
        raise ValueError("変更または削除を確認してください  " + ", ".join(conflicts + pending))
