#!/usr/bin/env python3
"""Deterministic evidence parser tests: no GPU, network, Docker or browser."""
import unittest
from vulkan_stage_results import summary, CASES, DIMENSIONS, STAGES


def fixture():
    cases = [dict(width=width, height=height, name=name, scenario=scenario, compared=compared,
                  prefixMs=[1.0, 1.5, 6.0, 9.0, 9.5, 9.25, 12.0])
             for width, height in DIMENSIONS for name, scenario, compared in CASES]
    return {"schema": 1, "mode": "vulkan-gpu-tail-stages", "software": False, "validation": False,
            "warmup": 2, "rounds": 8, "stages": list(STAGES), "cases": cases, "validationErrors": 0}


class StageResultsTest(unittest.TestCase):
    def test_complete(self):
        output = summary(fixture())
        self.assertEqual(len(output), 15)
        self.assertEqual(output[0]["totalMs"], 12.0)
        self.assertEqual(output[0]["addedMs"]["tail-analyze"], 4.5)
        self.assertEqual(output[0]["addedMs"]["tail-clear"], -0.25)
        self.assertEqual(sum(output[0]["addedMs"].values()), 12.0)

    def test_wrong_mode_or_incomplete(self):
        for key, value in (("software", True), ("validation", True), ("validationErrors", 1), ("rounds", 4),
                           ("mode", "vulkan-gpu-tail"), ("stages", list(STAGES[:6]))):
            with self.subTest(key=key), self.assertRaises(AssertionError):
                result = fixture(); result[key] = value; summary(result)
        result = fixture(); result["cases"].pop()
        with self.assertRaises(AssertionError):
            summary(result)

    def test_malformed_cases(self):
        for key, value in (("width", 1024), ("name", "noise"), ("compared", False), ("prefixMs", [1.0] * 6),
                           ("prefixMs", [1.0] * 6 + [float("nan")]), ("prefixMs", [1.0] * 6 + [-1.0]),
                           ("prefixMs", [1.0] * 6 + ["1"])):
            with self.subTest(key=key, value=value), self.assertRaises(AssertionError):
                result = fixture(); result["cases"][0][key] = value; summary(result)


if __name__ == "__main__":
    unittest.main()
