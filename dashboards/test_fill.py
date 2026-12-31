import json, os, subprocess, sys, tempfile, unittest

HERE = os.path.dirname(os.path.abspath(__file__))


class Deploy(unittest.TestCase):
    def run_fill(self, live_views, *args):
        with tempfile.TemporaryDirectory() as d:
            def put(name, value):
                path = os.path.join(d, name)
                with open(path, "w", encoding="utf-8") as f:
                    json.dump(value, f)
                return path
            dash = put("dash.json", {"views": [{"path": "a", "title": "@HOUSE@"}, {"path": "b"}]})
            extra = [] if live_views is None else ["--live", put("live.json", {"views": live_views})]
            return subprocess.run(
                [sys.executable, os.path.join(HERE, "fill.py"), put("values.json", {"HOUSE": "house"}),
                 "--dashboard", dash, *extra, *args], capture_output=True, text=True)

    def test_refuses_to_overwrite_a_newer_live_view(self):
        live = [{"path": "a", "title": "house"}, {"path": "b", "cards": ["added live"]}]
        got = self.run_fill(live)
        self.assertNotEqual(got.returncode, 0)
        self.assertEqual(got.stdout, "")
        self.assertIn("differs in: b", got.stderr)
        self.assertEqual(self.run_fill(live, "--change", "b").returncode, 0)

    def test_refuses_to_remove_a_live_view(self):
        got = self.run_fill([{"path": "c"}])
        self.assertIn("differs in: c", got.stderr)

    def test_writes_when_live_matches_or_only_gains_views(self):
        got = self.run_fill([{"path": "a", "title": "house"}])
        self.assertEqual(got.returncode, 0, got.stderr)
        self.assertIn('"house"', got.stdout)

    def test_needs_the_live_dashboard(self):
        self.assertNotEqual(self.run_fill(None).returncode, 0)


class Repo(unittest.TestCase):
    def test_the_dashboard_fills_with_the_example_values(self):
        got = subprocess.run(
            [sys.executable, os.path.join(HERE, "fill.py"), os.path.join(HERE, "values.example.json"), "--new"],
            capture_output=True, text=True)
        self.assertEqual(got.returncode, 0, got.stderr)
        self.assertNotIn("@HOUSE@", got.stdout)
        json.loads(got.stdout)


if __name__ == "__main__":
    unittest.main()
