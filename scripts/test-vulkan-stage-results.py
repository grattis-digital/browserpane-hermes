#!/usr/bin/env python3
"""Deterministic evidence parser tests: no GPU, network, Docker or browser."""
import unittest
from vulkan_stage_results import summary, CASES, DIMENSIONS, VARIANTS

PREFIX = {"base": [1.0, 1.5, 6.0, 9.0, 9.5, 9.25, 12.0], "lean": [0.5, 2.5, 3.0, 4.0, 4.5, 6.0],
          "split": [0.5, 2.5, 3.0, 6.0, 6.5, 6.25, 9.0], "dense": [0.5, 2.5, 2.75, 3.25, 3.75, 5.25]}


def fixture(software=False):
    cases = []
    for width, height in DIMENSIONS:
        tiles = ((width + 63) // 64) * ((height + 63) // 64)
        for name, acknowledged, scenario, compared in CASES:
            unchanged, changed = name == "unchanged", name == "changed"
            scroll = {"tile-scroll": 64, "tile-scroll-back": -64}.get(name, 0)
            variants = [dict(name=variant, outputBytes=10 if unchanged else 4000, outputDigest="00ff" * 4,
                             prefixMs=list(PREFIX[variant])) for variant, _ in VARIANTS]
            cases.append(dict(width=width, height=height, name=name, acknowledged=acknowledged, scenario=scenario,
                              compared=compared,
                              skipped=tiles if unchanged else 0 if changed else tiles - 3,
                              fills=0 if unchanged or changed else 1, refs=0,
                              qoi=0 if unchanged else tiles if changed else 2, scroll=scroll, variants=variants))
    return {"schema": 2, "mode": "vulkan-gpu-tail-stages", "software": software, "validation": False,
            "warmup": 2, "rounds": 8, "identicalOutput": True,
            "variants": [dict(name=name, stages=list(stages)) for name, stages in VARIANTS],
            "cases": cases, "validationErrors": 0}


class StageResultsTest(unittest.TestCase):
    def test_complete(self):
        output = summary(fixture())
        self.assertIs(output["identicalOutput"], True)
        self.assertEqual(len(output["cases"]), 24)
        self.assertEqual([case["name"] for case in output["cases"][:8]],
                         ["unchanged", "small", "scroll", "noise", "refresh", "changed", "tile-scroll",
                          "tile-scroll-back"])
        case = output["cases"][0]
        self.assertEqual(case["totalMs"], {"lean": 6.0, "base": 12.0, "split": 9.0, "dense": 5.25})
        self.assertEqual(case["addedMs"]["dense"]["tail-digest"], 0.25)
        self.assertEqual(case["addedMs"]["base"]["tail-analyze"], 4.5)
        self.assertEqual(case["addedMs"]["base"]["tail-clear"], -0.25)
        self.assertEqual(case["addedMs"]["lean"]["tail-compare"], 2.0)
        self.assertEqual(case["addedMs"]["split"]["tail-pack"], 2.75)
        for name, _ in VARIANTS:
            self.assertEqual(sum(case["addedMs"][name].values()), case["totalMs"][name])
        self.assertEqual((case["identical"], case["outputBytes"]), (True, 10))

    def test_variant_table(self):
        self.assertEqual([name for name, _ in VARIANTS][:3], ["lean", "base", "split"])
        for name, stages in VARIANTS:
            self.assertEqual(len(set(stages)), len(stages), name)
            self.assertEqual(len(PREFIX[name]), len(stages), name)

    def test_wrong_mode_or_incomplete(self):
        for key, value in (("software", True), ("validation", True), ("validationErrors", 1), ("rounds", 4),
                           ("mode", "vulkan-gpu-tail"), ("schema", 1), ("identicalOutput", False),
                           ("identicalOutput", 1), ("variants", fixture()["variants"][:3]),
                           ("variants", list(reversed(fixture()["variants"])))):
            with self.subTest(key=key), self.assertRaises(AssertionError):
                result = fixture(); result[key] = value; summary(result)
        result = fixture(); result["variants"][1]["stages"][1] = "tail-analyze"
        with self.assertRaises(AssertionError):
            summary(result)
        result = fixture(); result["variants"][0]["extra"] = 1
        with self.assertRaises(AssertionError):
            summary(result)
        result = fixture(); result["cases"].pop()
        with self.assertRaises(AssertionError):
            summary(result)

    def test_malformed_cases(self):
        for key, value in (("width", 1024), ("name", "noise"), ("compared", False), ("skipped", 0),
                           ("qoi", -1), ("fills", 1.0), ("scroll", 65), ("variants", [])):
            with self.subTest(key=key, value=value), self.assertRaises(AssertionError):
                result = fixture(); result["cases"][0][key] = value; summary(result)
        for key, value in (("name", "base"), ("outputBytes", 9), ("outputBytes", "10"), ("outputDigest", "00FF" * 4),
                           ("outputDigest", "00ff"), ("outputDigest", 255), ("prefixMs", [1.0] * 5),
                           ("prefixMs", [1.0] * 5 + [float("nan")]), ("prefixMs", [1.0] * 5 + [-1.0]),
                           ("prefixMs", [1.0] * 5 + ["1"])):
            with self.subTest(key=key, value=value), self.assertRaises(AssertionError):
                result = fixture(); result["cases"][0]["variants"][0][key] = value; summary(result)
        result = fixture(); result["cases"][0]["variants"][1], result["cases"][0]["variants"][2] = (
            result["cases"][0]["variants"][2], result["cases"][0]["variants"][1])
        with self.assertRaises(AssertionError):
            summary(result)

    def test_changed_case_encodes_every_tile(self):
        for key, value in (("qoi", 1), ("skipped", 1), ("fills", 1), ("scroll", 13)):
            with self.subTest(key=key), self.assertRaises(AssertionError):
                result = fixture(); result["cases"][5][key] = value; summary(result)

    def test_tile_scroll_cases_are_taken_as_scrolls(self):
        for index, key, value in ((6, "scroll", 0), (6, "scroll", -64), (7, "scroll", 64), (6, "acknowledged", 0),
                                  (7, "skipped", 2)):
            with self.subTest(index=index, key=key, value=value), self.assertRaises(AssertionError):
                result = fixture(); result["cases"][index][key] = value; summary(result)

    def test_differing_output(self):
        # Hardware keeps the timings of a run whose variants disagree, marked.
        for key, value in (("outputDigest", "11ff" * 4), ("outputBytes", 4001)):
            with self.subTest(key=key):
                result = fixture(); result["cases"][3]["variants"][1][key] = value
                with self.assertRaises(AssertionError):
                    summary(result)  # the worker claimed identical output
                result["identicalOutput"] = False
                output = summary(result)
                self.assertIs(output["identicalOutput"], False)
                self.assertEqual([case["identical"] for case in output["cases"]].count(False), 1)
                self.assertIs(output["cases"][3]["identical"], False)
                # The software fixture never passes with a difference.
                result["software"] = True
                with self.assertRaises(AssertionError):
                    summary(result, software=True)

    def test_software_fixture(self):
        self.assertIs(summary(fixture(software=True), software=True)["identicalOutput"], True)


if __name__ == "__main__":
    unittest.main()
