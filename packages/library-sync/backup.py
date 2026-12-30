"""Versioned Library backups in a dedicated restic repository."""
from contextlib import contextmanager
from datetime import datetime
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import selection
import subprocess
import tempfile

from storage import move, safe


TAG = "library-backup-v1"


def environment(root, initialize):
    repo = os.environ.get("LIBRARY_REPOSITORY", "")
    password = Path(os.environ.get("LIBRARY_PASSWORD_FILE", ""))
    if not password.is_absolute() or password.resolve().is_relative_to(root):
        raise ValueError("LIBRARY_PASSWORD_FILE は Library の外の絶対パスを指定してください")
    if Path(repo).is_absolute():
        local = Path(repo).resolve()
        if local.is_relative_to(root) or root.is_relative_to(local) or password.resolve().is_relative_to(local):
            raise ValueError("保存先は Library とパスワードファイルから分けてください")
    else:
        match = re.fullmatch(r"rclone:([\w .-]+):([^/\n][^\n]*)", repo)
        if not match or ".." in Path(match[2]).parts or not Path(match[2]).parts:
            raise ValueError("LIBRARY_REPOSITORY に rclone:接続名:専用フォルダ を指定してください")

    if initialize and not password.exists():
        password.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        fd = os.open(password, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        with os.fdopen(fd, "w") as stream:
            stream.write(secrets.token_urlsafe(32) + "\n")
            stream.flush()
            os.fsync(fd)
        print("復元用パスワードを作成しました。このファイルは別の安全な場所にも保管してください。")
    if not password.is_file() or password.stat().st_mode & 0o077:
        raise ValueError("復元用パスワードは所有者だけが読めるファイルを指定してください")
    env = {k: v for k, v in os.environ.items() if not k.startswith("RESTIC_")}
    return dict(env, RESTIC_REPOSITORY=repo, RESTIC_PASSWORD_FILE=str(password))


def restic(env, *args, cwd=None, capture=False):
    result = subprocess.run(["restic", *args], cwd=cwd, env=env,
                            stdout=subprocess.PIPE if capture else None,
                            stdin=subprocess.DEVNULL)
    if result.returncode:
        raise ValueError(f"restic {args[0]} に失敗しました。終了コード {result.returncode}")
    return result.stdout


@contextmanager
def staged(root, destination):
    target = destination.absolute()
    resolved = target.resolve()
    if os.path.lexists(target) or resolved.is_relative_to(root) or root.is_relative_to(resolved):
        raise ValueError("復元先には Library の外にある未使用のパスを指定してください")
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target.parent, prefix=".library-restore-") as stage:
        yield Path(stage)
        move(stage, target)
    print(f"復元しました  {target}")


@contextmanager
def backup_source(root):
    if not selection.enabled():
        yield root
        return
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp)
        keys = selection.selected(root, selection.files(root))
        if not keys:
            yield None
            return
        for key in keys:
            dest = stage / key
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(safe(root, key), dest)
        if selection.selected(root, selection.files(root)) != keys:
            raise ValueError("バックアップ中に対象が変わりました")
        yield stage


def run(root, action, snapshot, destination):
    env = environment(root, action == "backup-init")
    if action == "backup-init":
        restic(env, "init")
    elif action == "backup":
        with backup_source(root) as source:
            if source is None:
                print("バックアップ対象は0件です。既存の世代を保持します。")
                return
            restic(env, "backup", "--tag", TAG, "--skip-if-unchanged", "--group-by",
                   "host,paths,tags", ".", cwd=source)
    elif action == "backup-check":
        restic(env, "check", "--read-data")
    else:
        rows = json.loads(restic(env, "snapshots", "--tag", TAG, "--json", capture=True))
        rows.sort(key=lambda row: datetime.fromisoformat(row["time"]), reverse=True)
        if action == "snapshots":
            for row in rows:
                print(row["short_id"], row["time"])
            return
        matches = rows[:1] if snapshot == "latest" else [
            row for row in rows if row["id"].startswith(snapshot)]
        if len(matches) != 1:
            raise ValueError("復元する世代を特定できません。snapshots で確認してください")
        with staged(root, destination) as stage:
            restic(env, "restore", matches[0]["id"], "--verify", "--target", str(stage))
