"""Show and restore single files from the generations that sync already shared."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import json
import os
from pathlib import Path
import subprocess
import tempfile

from backup import environment, restic
from sharing import TAG, workspace
from storage import PREFIX, atomic, digest, move, safe


def generations(env):
    rows = json.loads(restic(env, "snapshots", "--no-lock", "--tag", TAG, "--json", capture=True))
    return sorted(rows, key=lambda row: datetime.fromisoformat(row["time"]))


def manifest(env, work, row):
    # Generations never change, so each manifest is fetched only once.
    cache = work / "manifests" / row["id"]
    if not cache.exists():
        data = restic(env, "dump", "--no-lock", row["id"], "/manifest", capture=True)
        json.loads(data)
        atomic(cache, data, True)
    return json.loads(cache.read_text())


def manifests(env, root, rows):
    work = workspace(root)
    (work / "manifests").mkdir(mode=0o700, parents=True, exist_ok=True)
    with ThreadPoolExecutor(4) as pool:
        return list(pool.map(lambda row: manifest(env, work, row), rows))


def log(root, path):
    safe(root, path)
    env = environment(root, False)
    rows = generations(env)
    seen = set()
    for row, entries in zip(rows, manifests(env, root, rows)):
        entry, host = entries.get(str(path)), row["hostname"]
        if entry is None:
            continue
        # A restore can repeat the same bytes on the same PC after a peer deletion.
        version = (entry[0], tuple(sorted(entry[1].items())))
        if version in seen:
            continue
        seen.add(version)
        when = datetime.fromisoformat(row["time"]).astimezone().strftime("%Y-%m-%d %H:%M")
        print(row["short_id"], when, host, entry[0][:12] if entry[0] else "削除")
    if not seen:
        raise ValueError(f"共有した世代に記録がありません  {path}")


def restore_file(root, path, snapshot, target):
    env = environment(root, False)
    dest = safe(root, path)
    if target:
        dest = target.absolute().parent.resolve() / target.name
        if dest.is_relative_to(root):
            safe(root, dest.relative_to(root))
        if dest.is_relative_to(workspace(root)):
            raise ValueError("同期記録の中には復元できません")
    if os.path.lexists(dest):
        raise ValueError(f"既存のファイルは上書きしません。--target で未使用のパスを指定してください  {dest}")
    rows = [row for row in generations(env) if row["id"].startswith(snapshot)]
    if len(rows) != 1:
        raise ValueError("復元する世代を特定できません。log で確認してください")
    value = manifests(env, root, rows)[0].get(str(path), [None])[0]
    if value is None:
        raise ValueError(f"この世代に資料がありません  {path}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=dest.parent, prefix=PREFIX, delete=False) as f:
        copy = Path(f.name)
        try:
            result = subprocess.run(["restic", "dump", "--no-lock", rows[0]["id"], "/" + value],
                                    env=env, stdin=subprocess.DEVNULL, stdout=f)
            os.fsync(f.fileno())
            if result.returncode or digest(copy) != value:
                raise ValueError("取り出した資料の内容が世代の記録と一致しません")
            move(copy, dest)
        finally:
            copy.unlink(missing_ok=True)
    print(f"復元しました  {dest}")
