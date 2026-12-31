"""Schedule properties independent of measurements."""
from collections import Counter
import unittest

from series import schedule, concurrency


def variants(names):
    return {k: {"state": f"S{k[1]}", "classpath": k[0]} for k in names}


class ScheduleTest(unittest.TestCase):
    def test_daily_excludes_controls(self):
        for scope in ("shared-v3", "native-v4", "fields"):
            labels = ["H0", "H1", "H2"] if scope == "fields" else ["H0"]
            self.assertEqual(labels, schedule("daily", scope, variants(labels)))
            with self.assertRaises(ValueError):
                schedule("daily", scope, variants(labels + ["M0"]))

    def test_formal_covers_every_permutation_once(self):
        from itertools import permutations
        for scope, labels in [("shared-v3", ["M0", "V0", "H0"]),
                              ("native-v4", ["M0", "H0"]),
                              ("fields", ["H0", "H1", "H2"])]:
            order = schedule("formal", scope, variants(labels))
            n = len(labels)
            blocks = [tuple(order[i:i+n]) for i in range(0, len(order), n)]
            self.assertEqual(Counter(blocks), Counter(permutations(labels)))
            self.assertEqual(list(blocks[0]), labels)
            for i in range(0, len(blocks), 2):
                self.assertEqual(blocks[i], blocks[i+1][::-1])

    def test_missing_controls_or_substitutions_are_rejected(self):
        for scope, names in [("shared-v3", ["M0", "H0"]), ("native-v4", ["M0", "V0", "H0"]),
                             ("fields", ["H0", "H1"]), ("fields", ["H0","H1","H2","M0","V0"])]:
            with self.assertRaises(ValueError):
                schedule("formal", scope, variants(names))
        for field, value in (("state", "S1"), ("classpath", "other")):
            items = variants(["H0", "H1", "H2"])
            items["H2"][field] = value
            with self.assertRaises(ValueError):
                schedule("formal", "fields", items)

    def test_actual_inflight_clients_required(self):
        waves = [(i, i, i+5) for i in range(4)]
        self.assertEqual(concurrency(waves, 4, 4), 4)
        for invalid in [[(i, i, i+1) for i in range(4)], waves[:-1],
                        waves[:3]+[(0, 1, 2)], waves[:3]+[(3, 1, 1)],
                        waves + [(0, 2, 6), (1, 6, 8), (2, 8, 10), (3, 10, 12)]]:
            with self.assertRaises(ValueError):
                concurrency(invalid, 4 if len(invalid) <= 4 else 8, 4)


class IdentityTest(unittest.TestCase):
    def test_runtime_pin_tracks_class_bytes_order_and_new_directories(self):
        import os
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from series import runtime_pin

        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            jar, classes, future = root / "a.jar", root / "classes", root / "future"
            jar.write_bytes(b"fixture")
            classes.mkdir()
            entry = classes / "Server.class"
            entry.write_bytes(b"one")
            paths = [str(jar), str(classes), str(future)]
            cp = root / "cp"
            cp.write_text(os.pathsep.join(paths))
            missing = root / "incomplete"
            missing.write_text(str(root / "cypher.jar"))
            with self.assertRaises(ValueError):
                runtime_pin(missing)
            original = runtime_pin(cp)
            entry.write_bytes(b"two")
            self.assertNotEqual(original, runtime_pin(cp))
            entry.write_bytes(b"one")
            future.mkdir()
            self.assertNotEqual(original, runtime_pin(cp))
            cp.write_text(os.pathsep.join(reversed(paths)))
            reordered = runtime_pin(cp)
            cp.write_text(os.pathsep.join(paths))
            self.assertNotEqual(reordered, runtime_pin(cp))
            (classes / "linked").symlink_to(jar)
            with self.assertRaises(ValueError):
                runtime_pin(cp)

    def test_missing_stable_and_wrong_runtime_are_detected(self):
        from series import verify_pins
        pins = {k: {"revision": k.lower() * 40, "runtime": k} for k in "ABC"}
        pins = dict(zip("HMV", pins.values()))
        actual = dict(H="A", M="B", V="C")
        verify_pins("formal", "shared-v3", pins, actual)
        with self.assertRaises(ValueError):
            verify_pins("formal", "shared-v3", pins, dict(actual, V="A"))
        with self.assertRaises(ValueError):
            verify_pins("formal", "shared-v3", {"H": pins["H"], "M": pins["M"]}, actual)
