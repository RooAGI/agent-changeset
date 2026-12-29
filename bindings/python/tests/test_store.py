import hashlib
import json
import pathlib
import tempfile
import threading
import unittest

from agent_changeset import Actor, ChangesetError, Edit, Store


class StoreTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = pathlib.Path(temp.name)
        self.project = self.temp / "project"
        self.project.mkdir()
        self.write(self.project, "a.txt", "one\n")

    def write(self, root, path, text):
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_bytes(text.encode())

    def open(self, **options):
        return Store(self.project, self.temp / "data", **options)

    def fails(self, code, work, *args, **options):
        with self.assertRaises(ChangesetError) as caught:
            work(*args, **options)
        self.assertEqual(caught.exception.code, code)
        return caught.exception

    def test_merges_lands_and_undoes(self):
        store = self.open()
        task = store.begin("t")
        self.write(task.root, "b.txt", "new\n")
        self.assertEqual(task.capture()["changes"], [{"path": "b.txt", "kind": "added", "sensitive": None}])
        merged = task.merge()
        self.assertEqual(merged["outcome"], "clean")
        self.assertEqual(task.merged(), merged)
        self.assertEqual(task.land(merged)["outcome"], "landed")
        self.assertEqual((self.project / "b.txt").read_bytes(), b"new\n")
        self.assertEqual(task.info()["status"], "landed")
        self.fails("stale_merge", task.land, merged)
        self.assertIsNone(task.merged())
        self.assertEqual(task.undo()["outcome"], "undone")
        self.assertFalse((self.project / "b.txt").exists())
        self.assertEqual([info["id"] for info in store.list()], ["t"])
        store.get("t").discard()
        self.fails("not_found", store.get, "t")
        self.assertGreater(store.usage()["store_bytes"], 0)
        self.assertEqual(store.recovered(), [])
        store.collect_garbage()
        store.destroy()

    def test_reports_conflicts_and_what_is_unresolved(self):
        task = self.open().begin("t")
        self.write(task.root, "a.txt", "task\n")
        self.write(self.project, "a.txt", "user\n")
        result = task.merge()
        self.assertEqual(result["outcome"], "conflicts")
        with self.assertRaises(ValueError):
            task.land(result)
        error = self.fails("unresolved", task.resolve, ["a.txt"])
        self.assertEqual(error.paths, ["a.txt"])
        self.assertIn("a.txt", str(error))
        with self.assertRaises(TypeError):
            task.resolve("a.txt")
        self.write(task.root, "a.txt", "both\n")
        self.assertEqual(task.resolve(["a.txt"]), [])
        self.assertEqual(task.land(task.merge())["outcome"], "landed")

    def test_the_example_in_the_docs(self):
        """Keep it the same as docs/javascripts/home.js."""
        lines = [
            "def login(user, password):",
            "  session = connect()",
            "  check(user, password)",
            "  session.open(user)",
            '  log("signed in")',
            "  return session",
        ]

        def file(**changes):
            changed = [changes.get(f"line{number}", line) for number, line in enumerate(lines)]
            return "\n".join(changed) + "\n"

        def read(root):
            return (root / "login.py").read_bytes().decode()

        store = self.open()
        timeout = "  session = connect(timeout=30)"
        retries = "  session = connect(retries=3)"
        both = "  session = connect(timeout=30, retries=3)"
        user = '  log("signed in", user)'
        for scene, change in [("apart", {"line4": user}), ("same", {"line1": retries})]:
            self.write(self.project, "login.py", file())
            a, b = store.begin(f"{scene}-a"), store.begin(f"{scene}-b")
            self.write(a.root, "login.py", file(line1=timeout))
            self.write(b.root, "login.py", file(**change))
            self.assertEqual(read(self.project), file())
            self.assertEqual(a.land(a.merge())["outcome"], "landed")
            self.assertEqual(read(self.project), file(line1=timeout))
            merged = b.merge()
            if scene == "apart":
                expected = file(line1=timeout, line4=user)
                self.assertEqual(read(b.root), expected)
            else:
                expected = file(line1=both)
                self.assertEqual(merged["outcome"], "conflicts")
                shown = [line for line in read(b.root).splitlines() if line[:7] not in ("<" * 7, "=" * 7, ">" * 7)]
                self.assertEqual(shown, [lines[0], timeout, retries, *lines[2:]])
                self.write(b.root, "login.py", expected)
                b.resolve(["login.py"])
                merged = b.merge()
            self.assertEqual(b.land(merged)["outcome"], "landed")
            self.assertEqual(read(self.project), expected)

    def test_asks_for_approval(self):
        task = self.open().begin("t")
        self.write(task.root, ".husky/pre-commit", "x")
        merged = task.merge()
        asked = task.land(merged)
        self.assertEqual((asked["outcome"], asked["changes"][0]["sensitive"]), ("needs_approval", "hook"))
        self.assertEqual(task.land(merged, approved=[".husky/pre-commit"])["outcome"], "landed")

    def test_says_who_changed_what(self):
        store = self.open()
        task = store.begin("t", Actor("writer", {"run": "7"}))
        self.write(task.root, "a.txt", "two\n")
        task.land(task.merge())
        edits = [
            Edit("a.txt", hashlib.sha256(b"two\n").hexdigest(), None),
            Edit("n/b.bin", None, b"\0\xff"),
            Edit("é.txt", None, "é"),
        ]
        self.assertEqual(store.apply(edits, Actor("editor"))["outcome"], "landed")
        self.assertEqual(store.apply(edits)["paths"], ["a.txt", "n/b.bin", "é.txt"])
        self.assertEqual((self.project / "n/b.bin").read_bytes(), b"\0\xff")
        self.assertFalse((self.project / "a.txt").exists())
        edited, landed = store.history()
        self.assertEqual((edited["action"], edited["actor"]["agent"]), ("edited", "editor"))
        self.assertEqual(landed["actor"], {"agent": "writer", "labels": {"run": "7"}})
        self.assertIn("-one\n+two\n", store.history_diff(landed["id"], "a.txt"))
        self.assertEqual(store.history(labels={"run": "7"}, path="a.txt", since_ms=0), [landed])
        self.assertEqual(store.history(limit=1), [edited])
        self.fails("invalid_options", store.history, action="typo")
        self.fails("invalid_options", store.begin, "u", Actor(""))

    def test_settings(self):
        self.write(self.project, "skip/x", "x")
        store = self.open(exclude=["skip/"], limits={"max_files": 1}, history={"keep_contents_days": 0})
        self.assertFalse((store.begin("t").root / "skip").exists())
        self.write(self.project, "b.txt", "b")
        self.fails("limit_exceeded", store.begin, "u")
        self.fails("invalid_options", self.open, limits={"typo": 1})
        config = self.temp / "config.json"
        config.write_text(json.dumps({"projectRoot": str(self.project), "dataDir": str(self.temp / "data")}))
        self.assertEqual(len(Store.from_config(config).list()), 1)

    def test_shares_folders_with_the_project(self):
        self.write(self.project, "node_modules/x.js", "x\n")
        store = self.open(link=["node_modules", "web/node_modules"])
        task = store.begin("t")
        self.assertEqual((task.root / "node_modules/x.js").read_bytes(), b"x\n")
        info = task.info()
        self.assertEqual((info["linked"], info["missing"]), (["node_modules"], ["web/node_modules"]))
        captured = task.capture()
        self.assertEqual(captured["changes"], [])
        self.assertEqual(captured["skipped"], [{"path": "node_modules", "reason": "linked"}])
        task.make_private(["node_modules"])
        self.write(task.root, "node_modules/x.js", "task\n")
        self.assertEqual((self.project / "node_modules/x.js").read_bytes(), b"x\n")
        self.fails("invalid_path", task.make_private, ["web"])
        task.discard()
        self.assertTrue((self.project / "node_modules/x.js").exists())

    def test_threads(self):
        store = self.open()
        problems = []

        def work(number):
            try:
                task = store.begin(f"t{number}")
                self.write(task.root, f"{number}.txt", "x")
                while task.land(task.merge())["outcome"] != "landed":
                    pass
            except Exception as error:  # reported below, in the test's own thread
                problems.append(error)

        threads = [threading.Thread(target=work, args=(number,)) for number in range(4)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(problems, [])
        self.assertEqual(len(list(self.project.iterdir())), 5)


if __name__ == "__main__":
    unittest.main()
