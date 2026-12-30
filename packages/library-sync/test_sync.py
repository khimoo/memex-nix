import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import pymupdf

from sharing import apply, combine


class TwoPCs(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.a = self.root / "a" / "Library"
        self.b = self.root / "b" / "別の場所"
        for folder in (self.a, self.b):
            folder.mkdir(parents=True)
        self.cli(self.a, "backup-init")

    def cli(self, root, *args, fail=False):
        env = dict(os.environ, LIBRARY_NODE=root.parent.name, LIBRARY_ROOT=str(root),
                   LIBRARY_REPOSITORY=str(self.root / "repo"),
                   LIBRARY_PASSWORD_FILE=str(self.root / "pass"),
                   XDG_CACHE_HOME=str(self.root / "cache"))
        p = subprocess.run([sys.executable, "-B", Path(__file__).with_name("cli.py"),
                            *(args or ("sync",))], env=env, capture_output=True, text=True)
        self.assertEqual(bool(p.returncode), fail, p.stderr)
        return p.stderr if fail else p.stdout

    def test_roundtrip(self):
        with pymupdf.open() as doc:
            doc.new_page()
            doc.save(self.a / "本.pdf")
        (self.a / "訳文").mkdir()
        note = Path("訳文/本.md")
        (self.a / note).write_text("初版")
        (self.a / ".hidden").write_text("private")
        (self.a / "link").symlink_to(self.a / note)
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual((self.b / "本.pdf").read_bytes(), (self.a / "本.pdf").read_bytes())
        self.assertEqual({p.name for p in self.b.iterdir()}, {"本.pdf", "訳文"})
        (self.b / note).write_text("追加")
        self.cli(self.b)
        self.cli(self.a)
        self.assertEqual((self.a / note).read_text(), "追加")
        self.cli(self.a, "backup")
        self.cli(self.a, "backup-check")
        self.cli(self.a, "restore", "--target", self.root / "restore")
        self.assertEqual((self.root / "restore" / note).read_text(), "追加")
        self.cli(self.b, "recover", "--target", self.root / "recovered")
        self.assertEqual((self.root / "recovered" / self.b.name / note).read_text(), "追加")
        (self.a / note).unlink()
        self.cli(self.a)
        self.assertIn(str(note), self.cli(self.b, fail=True))
        self.assertEqual((self.b / note).read_text(), "追加")

    def test_conflict_and_unsafe_path(self):
        a = {"x": ["one", {"a": 1}]}
        b = {"x": ["two", {"b": 1}]}
        self.assertEqual(combine(a, b), (a, ["x"]))
        with self.assertRaises(ValueError):
            apply(self.a, self.root, {}, {"../escape": ["a"*64, {}]})

    def filtering(self, include, exclude=()):
        env = patch.dict(os.environ, LIBRARY_INCLUDE=json.dumps(include), LIBRARY_EXCLUDE=json.dumps(exclude),
                         LIBRARY_FILE_FILTER=str(self.root / "filter"))
        env.start()
        self.addCleanup(env.stop)
        self.write_filter()
        for root in (self.a, self.b):
            self.disown(root)

    def write_filter(self, ending=""):
        script = self.root / "filter"
        script.write_text(f"""#!{sys.executable}
import sys
from pathlib import Path
disowned = Path(".disowned").read_bytes().split(b"\\0")
keys = sys.stdin.buffer.read().split(b"\\0")[:-1]
sys.stdout.buffer.write(b"".join(k + b"\\0" for k in keys if k not in disowned))
{ending}
""")
        script.chmod(0o700)

    def disown(self, root, *names):
        (root / ".disowned").write_bytes(b"\0".join(map(os.fsencode, names)))

    def test_dynamic_selection(self):
        self.filtering(["**/*.png", "**/*.csv"], ["**/target/**", "**/private.csv"])
        accepted = {"図.png", "data.csv", "nested/図.png", "改\n行.png"}
        disowned = ("owned.png", "inner/private.png", "秘\n密.png")
        for name in (*accepted, *disowned, ".hidden.png", "note.md", "private.csv",
                     "target/generated.png", "nested/target/generated.png"):
            file = self.a / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(name)
        self.disown(self.a, *disowned)

        self.write_filter("sys.exit(1)")
        for action in ("sync", "backup"):
            self.cli(self.b, action, fail=True)
        self.write_filter()
        self.assertIn("0件", self.cli(self.b, "backup"))
        self.cli(self.a)
        self.cli(self.b)
        self.cli(self.a, "backup")
        self.cli(self.a, "restore", "--target", self.root / "restore")
        self.cli(self.a, "recover", "--target", self.root / "recover")
        for folder in (self.b, self.root / "restore", self.root / "recover" / self.a.name):
            self.assertEqual({str(p.relative_to(folder)) for p in folder.rglob("*")
                              if p.is_file() and p.name != ".disowned"}, accepted)

        self.disown(self.b, "図.png")
        (self.b / "図.png").write_text("local")
        for name in ("図.png", "data.csv"):
            (self.a / name).write_text("remote")
        self.cli(self.a)
        (self.b / "note.md").write_text("not a candidate")
        for ending in ("sys.exit(1)", *(f"sys.stdout.buffer.write({name!r})"
                                        for name in (b"note.md\0", b"absent.png\0", b"data.csv"))):
            with self.subTest(ending=ending):
                self.write_filter(ending)
                for action in ("sync", "backup"):
                    self.cli(self.b, action, fail=True)
                self.assertEqual((self.b / "data.csv").read_text(), "data.csv")
        self.write_filter()
        self.cli(self.b)
        self.assertEqual((self.b / "data.csv").read_text(), "remote")
        self.assertEqual((self.b / "図.png").read_text(), "local")

    def test_ownership_changes(self):
        def write(root, text, *names):
            for name in names:
                (root / f"{name}.png").write_text(text)

        def read(root):
            return {p.stem: p.read_text() for p in root.glob("*.png")}

        self.filtering(["**/*.png"])
        names = ("edited", "both", "removed", "handed", "local")
        for text in ("v1", "v2"):
            write(self.b, text, *names)
            self.cli(self.b)
        self.cli(self.a)

        self.disown(self.b, *(f"{n}.png" for n in names))
        self.disown(self.a, "handed.png")
        write(self.b, "b", "edited", "both", "local")
        write(self.a, "a", "both", "handed", "local")
        self.cli(self.b)
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual(read(self.b), dict(edited="b", both="b", removed="v2", handed="v2", local="b"))

        for root in (self.a, self.b):
            self.disown(root)
        for name in ("removed", "handed"):
            (self.b / f"{name}.png").unlink()
        self.cli(self.a)
        held = self.cli(self.b, fail=True)
        self.assertEqual({n for n in names if n in held}, {"both", "removed", "local"})
        self.assertEqual(read(self.b), dict(edited="b", both="b", handed="a", local="b"))
        held = self.cli(self.a, fail=True)
        self.assertEqual({n for n in names if n in held}, {"both", "local"})
        self.assertEqual(read(self.a), dict(edited="b", both="a", removed="v2", handed="a", local="a"))
