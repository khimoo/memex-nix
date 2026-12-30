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

    def cli(self, root, *args, fail=False, fault=None):
        program = [Path(__file__).with_name("cli.py")]
        if fault:
            program = ["-c", f"import os, sys, cli, sharing, storage\n{fault}\ncli.main()"]
        env = dict(os.environ, LIBRARY_NODE=root.parent.name, LIBRARY_ROOT=str(root),
                   LIBRARY_REPOSITORY=str(self.root / "repo"),
                   LIBRARY_PASSWORD_FILE=str(self.root / "pass"),
                   XDG_CACHE_HOME=str(self.root / "cache"))
        p = subprocess.run([sys.executable, "-B", *program, *(args or ("sync",))], env=env,
                           cwd=Path(__file__).parent, capture_output=True, text=True)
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
        self.cli(self.b)
        self.assertFalse((self.b / note).exists())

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

    def write(self, root, **files):
        for name, text in files.items():
            (root / name).write_text(text)

    def tree(self, root):
        return {str(p.relative_to(root)): p.read_text() for p in root.rglob("*") if p.is_file()}

    def share(self, **files):
        self.write(self.a, **files)
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), files)

    def test_log_after_peer_delete_and_same_content_restore(self):
        self.share(x="v1", y="y", z="z")
        (self.b / "x").unlink()
        self.cli(self.b)
        self.cli(self.a)
        first = self.cli(self.a, "log", "x").split()[0]
        self.cli(self.a, "restore-file", "x", "--snapshot", first)
        self.cli(self.a)
        self.cli(self.b)
        rows = [line.split() for line in self.cli(self.b, "log", "x").splitlines()]
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[1][-1], "削除")
        self.assertEqual(rows[0][-1], rows[2][-1])
        self.assertNotEqual(rows[0][0], rows[2][0])

    def test_deletion_log_and_file_restore(self):
        self.share(x="v1", y="y", z="z")
        self.write(self.a, x="v2")
        self.cli(self.a)
        (self.a / "x").unlink()
        self.cli(self.a)
        self.assertIn("x", self.cli(self.b))  # Still at v1, which only an older generation holds.
        self.assertEqual(self.tree(self.b), dict(y="y", z="z"))

        log = [line.split() for line in self.cli(self.b, "log", "x").splitlines()]
        self.assertEqual(len(log), 3)
        self.assertEqual(log[-1][-1], "削除")
        first = log[0][0]
        self.cli(self.b, "log", "absent", fail=True)
        self.cli(self.b, "log", "../x", fail=True)
        self.cli(self.b, "restore-file", "x", "--snapshot", log[-1][0], fail=True)

        self.cli(self.b, "restore-file", "x", "--snapshot", first)
        self.cli(self.b)
        self.cli(self.a)
        self.assertEqual(self.tree(self.a), dict(x="v1", y="y", z="z"))

        self.write(self.a, x="v3")
        self.cli(self.a, "restore-file", "x", "--snapshot", first, fail=True)
        self.assertEqual((self.a / "x").read_text(), "v3")
        outside = self.root / "outside"
        outside.mkdir()
        (self.a / "link").symlink_to(outside)
        (self.root / "dangling").symlink_to(outside / "made")
        for target in (self.a / "link" / ".." / "a" / "Library" / "y", self.root / "dangling",
                       self.a.parent / ".Library-sync" / "x", self.a / ".hidden"):
            self.cli(self.a, "restore-file", "x", "--snapshot", first, "--target", target, fail=True)
        self.assertEqual(list(outside.iterdir()), [])
        self.cli(self.a, "restore-file", "x", "--snapshot", first, "--target", outside / "x")
        self.assertEqual((outside / "x").read_text(), "v1")

    def test_deletion_against_edit(self):
        self.share(x="v1", y="y", z="z")
        (self.a / "x").unlink()
        self.write(self.b, x="edited")
        self.cli(self.a)
        self.assertIn("x", self.cli(self.b, fail=True))
        self.assertIn("x", self.cli(self.a, fail=True))
        self.assertEqual((self.b / "x").read_text(), "edited")
        self.assertFalse((self.a / "x").exists())
        self.write(self.a, x="edited")
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual(self.tree(self.a), self.tree(self.b))

    def test_vanished_root_and_mass_deletion(self):
        files = {f"f{n}": str(n) for n in range(12)}
        self.share(**files)
        away = self.root / "away"
        self.a.rename(away)
        self.cli(self.a, fail=True)
        self.a.mkdir()
        self.cli(self.a, fail=True)
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), files)
        self.a.rmdir()
        away.rename(self.a)
        self.cli(self.a)
        self.assertNotIn("確認待ち", self.cli(self.a, "status"))

        # Moving every file keeps the contents, so it is not a mass deletion.
        (self.a / "moved").mkdir()
        for name in files:
            (self.a / name).rename(self.a / "moved" / name)
        self.cli(self.a)
        self.cli(self.b)
        moved = {f"moved/{name}": text for name, text in files.items()}
        self.assertEqual(self.tree(self.b), moved)

        for n in range(10):
            (self.a / "moved" / f"f{n}").unlink()
        self.cli(self.a, fail=True)
        self.assertIn("moved/f9", self.cli(self.a, "status"))
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), moved)
        self.cli(self.a, "sync", "--confirm-deletions")
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), {"moved/f10": "10", "moved/f11": "11"})

    def test_unrestorable_version_is_kept(self):
        self.share(x="v1", y="y", z="z")
        (self.a / "x").unlink()
        self.cli(self.a)
        restic = ["restic", "--no-cache", "-r", self.root / "repo", "-p", self.root / "pass"]
        rows = json.loads(subprocess.check_output([*restic, "snapshots", "--tag", "seq-1", "--json"]))
        subprocess.run([*restic, "forget", "--prune", rows[0]["id"]], check=True, capture_output=True)
        self.assertIn("x", self.cli(self.b, fail=True))
        self.assertEqual((self.b / "x").read_text(), "v1")
        self.cli(self.b)  # The held run published this PC's own copy, so the deletion is safe now.
        self.assertEqual(self.tree(self.b), dict(y="y", z="z"))

    def test_interrupted_deletion(self):
        crashes = ("sharing.discard = lambda p, old: (storage.move(p, storage.aside(p)), os._exit(9))",
                   "real = sharing.discard\n"
                   "sharing.discard = lambda p, old: (real(p, old), os._exit(9))")
        self.share(x="v1", x2="v1b", y="y", z="z", w="w", v="v")
        for fault in crashes:
            with self.subTest(fault=fault):
                for name in ("x", "x2"):
                    (self.a / name).unlink()
                self.cli(self.a)
                self.cli(self.b, fail=True, fault=fault)
                self.cli(self.b)
                self.assertEqual(self.tree(self.b), dict(y="y", z="z", w="w", v="v"))
                self.cli(self.a)
                self.write(self.a, x="v1", x2="v1b")
                self.cli(self.a)
                self.cli(self.b)
        # The file comes back on the other PC before the interrupted run resumes.
        (self.a / "x").unlink()
        self.cli(self.a)
        self.cli(self.b, fail=True, fault=crashes[1])
        self.write(self.a, x="again")
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual((self.b / "x").read_text(), "again")

    def test_edit_during_sync(self):
        self.share(x="v1", y="y", z="z")
        (self.a / "x").unlink()
        self.write(self.a, y="new")
        self.cli(self.a)
        edit = ("real = sharing.{0}\n"
                "sharing.{0} = lambda p, *rest: (p.write_text('mine'), real(p, *rest))")
        self.cli(self.b, fail=True, fault=edit.format("discard"))
        self.assertEqual(self.tree(self.b), dict(x="mine", y="y", z="z"))
        self.write(self.a, z="new")
        self.cli(self.a)
        self.cli(self.b, fail=True, fault=edit.format("overwrite"))
        self.assertEqual(self.tree(self.b), dict(x="mine", y="mine", z="z"))
        held = self.cli(self.b, fail=True).split()
        self.assertEqual({name.strip(",") for name in held[1:]}, {"x", "y"})
        self.assertEqual(self.tree(self.b), dict(x="mine", y="mine", z="new"))

    def test_older_client_deletions_need_confirmation(self):
        self.share(old="old", x="x", y="y", z="z")
        state = self.a.parent / ".Library-sync" / "state.json"
        data = json.loads(state.read_text())
        del data["deletions"]
        state.write_text(json.dumps(data))
        (self.a / "old").unlink()
        self.cli(self.a)
        self.assertIn("old", self.cli(self.b, fail=True))
        (self.a / "x").unlink()
        self.cli(self.a)
        self.assertIn("old", self.cli(self.b, fail=True))
        self.assertEqual(self.tree(self.b), dict(old="old", y="y", z="z"))
        status = self.cli(self.a, "status")
        self.assertIn("old", status)
        self.assertIn("保留 1件", status)
        self.cli(self.a, "sync", "--confirm-deletions")
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), dict(y="y", z="z"))

    def test_deletions_outside_the_shared_folder(self):
        self.filtering(["**"])
        for name in ("owned", "keep1", "keep2", "swap"):
            (self.a / name).write_text(name)
        (self.a / "dir").mkdir()
        (self.a / "dir" / "inner").write_text("inner")
        self.cli(self.a)
        self.cli(self.b)
        self.disown(self.a, "owned")
        (self.a / "owned").unlink()
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual((self.b / "owned").read_text(), "owned")

        (self.a / "dir").rename(self.root / "elsewhere")
        (self.a / "dir").symlink_to(self.root / "elsewhere")
        self.cli(self.a, fail=True)
        self.cli(self.b)
        self.assertEqual((self.b / "dir" / "inner").read_text(), "inner")
        (self.a / "dir").unlink()

        (self.a / "dir").write_text("now a file")
        (self.a / "swap").unlink()
        (self.a / "swap").mkdir()
        (self.a / "swap" / "inner").write_text("now a folder")
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual((self.b / "dir").read_text(), "now a file")
        self.assertEqual((self.b / "swap" / "inner").read_text(), "now a folder")

    def folders(self, *names):
        env = patch.dict(os.environ, LIBRARY_FOLDERS=json.dumps(names))
        env.start()
        self.addCleanup(env.stop)
        for root in (self.a, self.b):
            for name in names:
                (root / name).mkdir()

    def test_only_named_folders(self):
        self.folders("books", "desks")
        self.write(self.a, **{f"books/{n}": str(n) for n in range(30)}, **{"desks/1": "d1", "desks/2": "d2"},
                   outside="private")
        (self.a / "notes").mkdir()
        self.write(self.a, **{"notes/n": "private"})
        shared = {k: v for k, v in self.tree(self.a).items() if k.startswith(("books/", "desks/"))}
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), shared)
        self.cli(self.a, "backup")
        self.cli(self.a, "restore", "--target", self.root / "restore")
        self.assertEqual(self.tree(self.root / "restore"), shared)

        # A move between folders reaches the other PC as one change.
        (self.a / "books" / "0").rename(self.a / "desks" / "moved")
        self.cli(self.a)
        self.cli(self.b)
        shared["desks/moved"] = shared.pop("books/0")
        self.assertEqual(self.tree(self.b), shared)

        # An emptied small folder is held, even though most files of the collection remain.
        for path in (self.a / "desks").iterdir():
            path.unlink()
        self.cli(self.a, fail=True)
        (self.a / "desks").rmdir()
        for action in ("sync", "backup"):
            self.cli(self.a, action, fail=True)
        (self.a / "desks").symlink_to(self.b / "desks")
        for action in ("sync", "backup"):
            self.cli(self.a, action, fail=True)
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), shared)

    def test_first_meeting_of_two_filled_folders(self):
        mine, theirs = dict(same="s", edited="a", only_a="a"), dict(same="s", edited="b", only_b="b")
        self.write(self.a, **mine)
        self.write(self.b, **theirs)
        self.cli(self.a)
        held = self.cli(self.b, fail=True)
        self.assertEqual({n for n in mine | theirs if n in held}, {"edited", "only_a", "only_b"})
        self.assertEqual((self.tree(self.a), self.tree(self.b)), (mine, theirs))

        (self.b / "only_b").unlink()
        self.write(self.b, edited="a", only_a="a")
        self.cli(self.b)
        self.write(self.a, later="1")  # The gate opens for both PCs once one of them has joined.
        self.cli(self.a)
        self.cli(self.b)
        self.assertEqual(self.tree(self.a), self.tree(self.b))
        self.assertEqual(self.tree(self.a), mine | {"later": "1"})

    def test_first_meeting_after_both_published(self):
        self.write(self.a, same="s", edited="a", only_a="a")
        self.write(self.b, same="s", edited="b", only_b="b")
        # Both PCs publish before either sees the other.
        blind = "real = sharing.latest\nsharing.latest = lambda rows: {{k: v for k, v in real(rows).items() if k == {!r}}}"
        for root in (self.a, self.b):
            self.cli(root, fault=blind.format(root.parent.name))
        for root in (self.a, self.b):
            self.cli(root, fail=True)
        self.assertEqual(self.tree(self.a), dict(same="s", edited="a", only_a="a"))
        self.assertEqual(self.tree(self.b), dict(same="s", edited="b", only_b="b"))
        self.assertIn("edited", self.cli(self.b, "sync", "--confirm-merge", fail=True))
        self.assertEqual(self.tree(self.b), dict(same="s", edited="b", only_a="a", only_b="b"))
        self.assertIn("edited", self.cli(self.a, fail=True))
        self.assertEqual(self.tree(self.a), dict(same="s", edited="a", only_a="a", only_b="b"))

    def test_first_copy_resumes_after_a_crash(self):
        files = dict(x="1", y="2", z="3")
        self.write(self.a, **files)
        self.cli(self.a)
        self.cli(self.b, fail=True, fault="real = sharing.atomic\n"
                 "sharing.atomic = lambda p, *rest: (real(p, *rest), p.name == 'y' and os._exit(9))")
        self.assertEqual(self.tree(self.b), dict(x="1", y="2"))
        self.assertNotIn("最終確認", self.cli(self.b, "status"))
        self.cli(self.b)
        self.assertEqual(self.tree(self.b), files)
