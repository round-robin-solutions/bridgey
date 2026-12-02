"""protocol/test-vectors/files-large-v1.json is what protocol/tools/large_vectors.py writes (no hand edits)."""
import importlib.util
import json
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]


class LargeVectorsTest(unittest.TestCase):
    def test_checked_in_vectors_match_the_generator(self):
        spec = importlib.util.spec_from_file_location("large_vectors", ROOT / "protocol/tools/large_vectors.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        checked_in = json.loads((ROOT / "protocol/test-vectors/files-large-v1.json").read_text(encoding="utf-8"))
        self.assertEqual(checked_in, json.loads(json.dumps(module.out)), "run python3 protocol/tools/large_vectors.py")

    def test_the_key_is_a_listed_draft(self):
        contract = json.loads((ROOT / "protocol/messages.json").read_text(encoding="utf-8"))
        vectors = json.loads((ROOT / "protocol/test-vectors/files-large-v1.json").read_text(encoding="utf-8"))
        feature = next(f for f in contract["features"] if f["key"] == vectors["feature"])
        self.assertEqual(feature["v1"], "draft")

    def test_each_group_has_both_answers(self):
        vectors = json.loads((ROOT / "protocol/test-vectors/files-large-v1.json").read_text(encoding="utf-8"))
        for group in ("negotiation", "offerSize"):
            answers = {c["expect"] for c in vectors[group]}
            self.assertEqual(answers, {True, False}, group)


if __name__ == "__main__":
    unittest.main()
