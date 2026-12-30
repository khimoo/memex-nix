import ctypes
import hashlib
import os
from pathlib import Path
import stat
import tempfile

import pymupdf


# Hidden, so an interrupted run never shares its own temporary files.
PREFIX = ".library-sync-"
NOREPLACE, EXCHANGE = 1, 2


def move(source, target, flag=NOREPLACE):
    # Linux RENAME_NOREPLACE also protects against files created outside our lock.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    if rename(-100, os.fsencode(source), -100, os.fsencode(target), flag):
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), str(target))


def regular(path):
    return stat.S_ISREG(path.lstat().st_mode)


def fingerprint(path):
    s = path.lstat()
    return [s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns]


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def atomic(path, data, replace=False):
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=PREFIX, delete=False) as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    try:
        (os.replace if replace else move)(f.name, path)
    finally:
        Path(f.name).unlink(missing_ok=True)


def holds(path, value):
    return regular(path) and digest(path) == value


def overwrite(path, data, old):
    """Replace only the version we expect. An edit that slipped in goes back."""
    with tempfile.TemporaryDirectory(dir=path.parent, prefix=PREFIX) as tmp:
        new = Path(tmp) / "new"
        atomic(new, data)
        move(new, path, EXCHANGE)
        if not holds(new, old):
            move(new, path, EXCHANGE)
            raise ValueError(f"同期中に変更されました  {path}")


def aside(path):
    return path.with_name(PREFIX + sha(os.fsencode(path.name))[:16])


def discard(path, old):
    """Delete only the version we expect. The fixed name lets the next run finish or undo it."""
    held = aside(path)
    move(path, held)
    if not holds(held, old):
        move(held, path)
        raise ValueError(f"同期中に変更されました  {path}")
    held.unlink()


def safe(root, path):
    path = Path(path)
    if path.is_absolute() or any(p.startswith(".") for p in path.parts):
        raise ValueError(f"同期できないパス  {path}")
    target = root
    for part in path.parts:
        target /= part
        if target.is_symlink():
            raise ValueError(f"リンクを経由するパス  {path}")
    return target


def validate(data):
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        if not doc.is_pdf or not doc.page_count or doc.is_repaired:
            raise ValueError("PDFが不完全です")
