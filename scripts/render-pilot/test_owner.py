"""Ownership regressions require neither Docker nor a Raspberry Pi."""
import copy
import unittest
from unittest.mock import Mock, patch
from owner import RenderOwner


class OwnerTests(unittest.TestCase):
    def test_diagnostics_and_damage_readback_require_explicit_boolean_flags(self):
        self.assertEqual(RenderOwner.features_from({}), {key: False for key in
            ("damageReadback", "damageAnalysis", "captureTimings", "nativeDamageTrace", "stockGpuTrace", "stockGpuWorkloads", "heavyWorkloads")})
        self.assertEqual(RenderOwner.features_from({"damageReadback": True})["damageReadback"], True)
        for value in ("1", 1, None, [], {}):
            for key in ("captureTimings", "damageAnalysis", "damageReadback", "nativeDamageTrace", "stockGpuTrace", "stockGpuWorkloads", "heavyWorkloads"):
                with self.assertRaises(AssertionError):
                    RenderOwner.features_from({key: value})

    def test_stock_trace_rejects_missing_workload_and_competing_traces(self):
        for config in ({"stockGpuTrace": True},
                       {"stockGpuTrace": True, "stockGpuWorkloads": True, "nativeDamageTrace": True},
                       {"stockGpuTrace": True, "stockGpuWorkloads": True, "customChromium": {"sha256": "a" * 64}}):
            with self.assertRaises(AssertionError):
                RenderOwner.features_from(config)
        self.assertTrue(RenderOwner.features_from({"stockGpuTrace": True, "stockGpuWorkloads": True})["stockGpuTrace"])

    def test_heavy_workloads_are_opt_in_and_reject_tracing_and_timing_logs(self):
        self.assertFalse(RenderOwner.features_from({})["heavyWorkloads"])
        for extra in ({}, {"stockGpuWorkloads": True}, {"damageReadback": True, "damageAnalysis": True},
                      {"customChromium": {"sha256": "a" * 64}}):
            self.assertTrue(RenderOwner.features_from({"heavyWorkloads": True, **extra})["heavyWorkloads"])
        for extra in ({"captureTimings": True}, {"nativeDamageTrace": True},
                      {"stockGpuTrace": True, "stockGpuWorkloads": True}):
            with self.assertRaisesRegex(AssertionError, "Heavy workloads cannot mix", msg=extra):
                RenderOwner.features_from({"heavyWorkloads": True, **extra})
            self.assertFalse(RenderOwner.features_from(extra)["heavyWorkloads"])

    def test_rendering_experiments_accept_only_qualified_flags_and_resources(self):
        self.assertEqual(RenderOwner.lab_from({}), {"chromiumFlags": [], "cpuShares": 128, "niceLimit": False, "refreshHz": 60,
                                                    "presentPacing": "off", "presentHoldMs": 100, "tailVariant": "lean",
                                                    "keepWarmMs": 0, "ackWindow": 1})
        chosen = {"chromiumFlags": ["--gpu-rasterization-msaa-sample-count=0", "--num-raster-threads=3",
                                    "--default-tile-width=512", "--default-tile-height=512", "--enable-zero-copy"],
                  "cpuShares": 1024, "niceLimit": True, "refreshHz": 60, "presentPacing": "off", "presentHoldMs": 100,
                  "tailVariant": "lean", "keepWarmMs": 0, "ackWindow": 1}
        self.assertEqual(RenderOwner.lab_from(chosen), chosen)
        for flags in (["--no-sandbox"], ["--disable-gpu-sandbox"], ["--use-angle=vulkan"], ["--disable-gpu-rasterization"],
                      ["--num-raster-threads=3 --no-sandbox"], ["--num-raster-threads=9"], ["--enable-zero-copy=1"],
                      ["--num-raster-threads=2", "--num-raster-threads=3"], "--enable-zero-copy", [1], ["--enable-zero-copy"] * 9):
            with self.assertRaises(AssertionError, msg=flags):
                RenderOwner.lab_from({"chromiumFlags": flags})
        for key, value in (("cpuShares", 2048), ("cpuShares", "512"), ("cpuShares", True), ("niceLimit", 1), ("niceLimit", "true")):
            with self.assertRaises(AssertionError, msg=key):
                RenderOwner.lab_from({key: value})

    def test_advertised_refresh_is_bounded_and_needs_the_custom_display(self):
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "refreshHz": 30})["refreshHz"], 30)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "refreshHz": 60})["refreshHz"], 60)
        for config in ({"mode": "cpu", "refreshHz": 30}, {"refreshHz": 30}, {"mode": "gpu-tail", "refreshHz": 9},
                       {"mode": "gpu-tail", "refreshHz": 61}, {"mode": "gpu-tail", "refreshHz": "30"},
                       {"mode": "gpu-tail", "refreshHz": 30.0}, {"mode": "gpu-tail", "refreshHz": True}):
            with self.assertRaises(AssertionError, msg=config):
                RenderOwner.lab_from(config)

    def fixture(self):
        owner = RenderOwner.__new__(RenderOwner)
        owner.token, owner.containers = "fixture", {"browser": "a" * 64}
        host = {"OomKillDisable": None, "Privileged": False, "Memory": 1610612736}
        owner.expected = {"browser": {"image": "sha256:" + "b" * 64, "host": host, "mounts": []}}
        current = {"Id": "a" * 64, "Image": "sha256:" + "b" * 64,
                   "Config": {"User": "10000:10000", "Labels": {owner.LABEL: "fixture"}},
                   "HostConfig": copy.deepcopy(host), "Mounts": []}
        owner.inspect = lambda *_: current
        return owner, current

    def test_only_equivalent_oom_false_normalization_is_accepted(self):
        owner, current = self.fixture()
        current["HostConfig"]["OomKillDisable"] = False
        self.assertEqual(owner.owned("browser"), current)
        current["HostConfig"]["OomKillDisable"] = True
        with self.assertRaisesRegex(AssertionError, "OomKillDisable"):
            owner.owned("browser")

    def test_present_pacing_is_one_of_three_arms_and_needs_the_custom_display(self):
        for pacing in ("off", "vsync", "paced"):
            self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "presentPacing": pacing})["presentPacing"], pacing)
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "presentPacing": "paced", "presentHoldMs": 250})["presentHoldMs"], 250)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "presentPacing": "off"})["presentPacing"], "off")
        for config in ({"mode": "cpu", "presentPacing": "paced"}, {"presentPacing": "vsync"},
                       {"mode": "gpu-tail", "presentPacing": True}, {"mode": "gpu-tail", "presentPacing": "on"},
                       {"mode": "gpu-tail", "presentPacing": "paced", "presentHoldMs": 19},
                       {"mode": "gpu-tail", "presentPacing": "paced", "presentHoldMs": 501},
                       {"mode": "gpu-tail", "presentPacing": "paced", "presentHoldMs": "250"},
                       {"mode": "gpu-tail", "presentPacing": "paced", "presentHoldMs": True},
                       {"mode": "gpu-tail", "presentPacing": "vsync", "presentHoldMs": 250},
                       {"mode": "gpu-tail", "presentHoldMs": 250}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_foreign_identity_image_label_mount_or_resource_is_rejected(self):
        for mutation in [lambda c: c.update(Id="c" * 64), lambda c: c.update(Image="different"),
                         lambda c: c["Config"]["Labels"].clear(), lambda c: c.update(Mounts=[{}]),
                         lambda c: c["HostConfig"].update(Memory=2147483648)]:
            owner, current = self.fixture()
            mutation(current)
            with self.assertRaises((AssertionError, KeyError)):
                owner.owned("browser")

    def test_lan_approval_is_required_before_any_docker_access(self):
        with patch.object(RenderOwner, "docker") as docker:
            with self.assertRaises(AssertionError):
                RenderOwner({"allowLan": False, "mode": "cpu"})
            docker.assert_not_called()

    def test_failed_container_cleanup_keeps_firewall_restrictions(self):
        owner, current = self.fixture()
        current["Image"] = "foreign"
        owner.volume = owner.network = None
        owner.record = {}
        owner.firewall = Mock()
        owner.save = Mock()
        with self.assertRaises(AssertionError):
            owner.close()
        owner.firewall.close.assert_not_called()
        self.assertFalse(owner.record["cleaned"])
        self.assertTrue(owner.record["cleanupErrors"])

    def test_tail_variant_is_a_known_stage_list_of_the_gpu_display(self):
        for variant in ("base", "lean", "split", "dense"):
            self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "tailVariant": variant})["tailVariant"], variant)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "tailVariant": "lean"})["tailVariant"], "lean")
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail"})["tailVariant"], "lean")
        for config in ({"mode": "cpu", "tailVariant": "base"}, {"tailVariant": "base"},
                       {"mode": "gpu-tail", "tailVariant": "fast"}, {"mode": "gpu-tail", "tailVariant": True},
                       {"mode": "gpu-tail", "tailVariant": ""}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_keep_warm_is_a_bounded_window_of_the_gpu_display(self):
        for warm in (0, 1, 3000, 60000):
            self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "keepWarmMs": warm})["keepWarmMs"], warm)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "keepWarmMs": 0})["keepWarmMs"], 0)
        for config in ({"mode": "cpu", "keepWarmMs": 3000}, {"keepWarmMs": 3000}, {"mode": "gpu-tail", "keepWarmMs": -1},
                       {"mode": "gpu-tail", "keepWarmMs": 60001}, {"mode": "gpu-tail", "keepWarmMs": "3000"},
                       {"mode": "gpu-tail", "keepWarmMs": 3000.0}, {"mode": "gpu-tail", "keepWarmMs": True}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_ack_window_is_one_or_two_batches_of_the_gpu_display(self):
        for window in (1, 2):
            self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "ackWindow": window})["ackWindow"], window)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "ackWindow": 1})["ackWindow"], 1)
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail"})["ackWindow"], 1)
        for config in ({"mode": "cpu", "ackWindow": 2}, {"ackWindow": 2}, {"mode": "gpu-tail", "ackWindow": 0},
                       {"mode": "gpu-tail", "ackWindow": 3}, {"mode": "gpu-tail", "ackWindow": "2"},
                       {"mode": "gpu-tail", "ackWindow": 2.0}, {"mode": "gpu-tail", "ackWindow": True},
                       {"mode": "gpu-tail", "ackWindow": None}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)


if __name__ == "__main__":
    unittest.main()
