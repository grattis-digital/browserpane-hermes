"""Ownership regressions require neither Docker nor a Raspberry Pi."""
import base64
import copy
import unittest
from unittest.mock import Mock, patch
from owner import RenderOwner
from run import RenderServer


class OwnerTests(unittest.TestCase):
    def test_diagnostics_and_damage_readback_require_explicit_boolean_flags(self):
        self.assertEqual(RenderOwner.features_from({}), {key: False for key in
            ("damageReadback", "damageAnalysis", "captureTimings", "nativeDamageTrace", "stockGpuTrace", "stockGpuWorkloads", "heavyWorkloads",
             "videoWorkload")})
        self.assertEqual(RenderOwner.features_from({"damageReadback": True})["damageReadback"], True)
        for value in ("1", 1, None, [], {}):
            for key in ("captureTimings", "damageAnalysis", "damageReadback", "nativeDamageTrace", "stockGpuTrace", "stockGpuWorkloads", "heavyWorkloads",
                        "videoWorkload"):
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

    def test_video_workload_is_opt_in_and_rejects_tracing_and_timing_logs(self):
        self.assertFalse(RenderOwner.features_from({})["videoWorkload"])
        for extra in ({}, {"heavyWorkloads": True}, {"stockGpuWorkloads": True}):
            self.assertTrue(RenderOwner.features_from({"videoWorkload": True, **extra})["videoWorkload"])
        for extra in ({"captureTimings": True}, {"nativeDamageTrace": True},
                      {"stockGpuTrace": True, "stockGpuWorkloads": True}):
            with self.assertRaisesRegex(AssertionError, "video workload cannot mix", msg=extra):
                RenderOwner.features_from({"videoWorkload": True, **extra})

    def test_rendering_experiments_accept_only_qualified_flags_and_resources(self):
        self.assertEqual(RenderOwner.lab_from({}), {"backgroundTabs": "throttle", "pauseHiddenViewers": False, "idleSuspendS": 0,
                                                    "videoStats": False, "hintHoldMs": 0,
                                                    "chromiumFlags": [], "cpuShares": 128, "niceLimit": False, "refreshHz": 60,
                                                    "presentPacing": "off", "presentHoldMs": 100, "tailVariant": "lean",
                                                    "keepWarmMs": 0, "ackWindow": 1, "tileHistory": False,
                                                    "tileCodec": "zstd", "tileGroup": False,
                                                    "linkCongestion": "cubic", "linkUrgentStream": False})
        chosen = {"backgroundTabs": "run", "pauseHiddenViewers": True, "idleSuspendS": 10, "videoStats": True, "hintHoldMs": 1500,
                  "chromiumFlags": ["--gpu-rasterization-msaa-sample-count=0", "--num-raster-threads=3",
                                    "--default-tile-width=512", "--default-tile-height=512", "--enable-zero-copy"],
                  "cpuShares": 1024, "niceLimit": True, "refreshHz": 60, "presentPacing": "off", "presentHoldMs": 100,
                  "tailVariant": "lean", "keepWarmMs": 0, "ackWindow": 1, "tileHistory": False,
                  "tileCodec": "zstd", "tileGroup": False, "linkCongestion": "cubic", "linkUrgentStream": False}
        self.assertEqual(RenderOwner.lab_from(chosen), chosen)
        caches = ["--gpu-program-cache-size-kb=32768", "--gpu-disk-cache-size-kb=65536"]
        self.assertEqual(RenderOwner.lab_from({"chromiumFlags": caches})["chromiumFlags"], caches)
        for flags in (["--gpu-program-cache-size-kb=0"], ["--gpu-disk-cache-size-kb=1000000"], ["--gpu-program-cache-size-kb"],
                      ["--gpu-program-cache-size-kb=16384", "--gpu-program-cache-size-kb=32768"]):
            with self.assertRaises(AssertionError, msg=flags):
                RenderOwner.lab_from({"chromiumFlags": flags})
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
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "refreshHz": "auto"})["refreshHz"], "auto")
        for config in ({"mode": "cpu", "refreshHz": 30}, {"refreshHz": 30}, {"mode": "gpu-tail", "refreshHz": 9},
                       {"mode": "cpu", "refreshHz": "auto"}, {"mode": "gpu-tail", "refreshHz": "Auto"},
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

    def test_gpu_tail_run_refuses_a_browser_that_serves_the_software_fallback(self):
        owner = RenderOwner.__new__(RenderOwner)
        owner.config, owner.execute = {"mode": "gpu-tail"}, Mock()
        owner.refuse_fallback()
        owner.execute.assert_called_once_with("test", "!", "-e", "/tmp/bpane/gpu-fallback")
        owner.execute.side_effect = RuntimeError("Docker exec failed: ")
        with self.assertRaisesRegex(AssertionError, "software fallback"):
            owner.refuse_fallback()
        # The CPU arm has no fallback to mistake for anything.
        owner.config, owner.execute = {"mode": "cpu"}, Mock()
        owner.refuse_fallback()
        owner.execute.assert_not_called()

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

    def test_ack_window_is_one_to_four_batches_of_the_gpu_display(self):
        for window in (1, 2, 3, 4):
            self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "ackWindow": window})["ackWindow"], window)
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "ackWindow": 1})["ackWindow"], 1)
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail"})["ackWindow"], 1)
        for config in ({"mode": "cpu", "ackWindow": 2}, {"mode": "cpu", "ackWindow": 4}, {"ackWindow": 2},
                       {"mode": "gpu-tail", "ackWindow": 0}, {"mode": "gpu-tail", "ackWindow": 5},
                       {"mode": "gpu-tail", "ackWindow": "auto"}, {"mode": "gpu-tail", "ackWindow": "2"},
                       {"mode": "gpu-tail", "ackWindow": 2.0}, {"mode": "gpu-tail", "ackWindow": True},
                       {"mode": "gpu-tail", "ackWindow": None}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_tile_codec_and_groups_are_named_choices(self):
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "tileCodec": "qoi", "tileGroup": True})["tileCodec"], "qoi")
        self.assertIs(RenderOwner.lab_from({"mode": "gpu-tail", "tileGroup": True})["tileGroup"], True)
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail", "tileGroup": "all"})["tileGroup"], "all")
        self.assertEqual(RenderOwner.lab_from({"mode": "gpu-tail"})["tileCodec"], "zstd")
        for config in ({"mode": "gpu-tail", "tileCodec": "qoi"}, {"mode": "cpu", "tileCodec": "png"}, {"mode": "cpu", "tileCodec": None},
                       {"mode": "cpu", "tileGroup": "zstd"}, {"mode": "cpu", "tileGroup": 1},
                       {"mode": "cpu", "tileGroup": "zstd-all"}, {"mode": "cpu", "tileGroup": "ALL"}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_idle_cost_and_video_settings_are_bounded(self):
        for config in ({"backgroundTabs": "off"}, {"backgroundTabs": True}, {"pauseHiddenViewers": 1}, {"idleSuspendS": 5},
                       {"idleSuspendS": 121}, {"idleSuspendS": True}, {"idleSuspendS": 10.0}, {"videoStats": "1"},
                       {"hintHoldMs": -1}, {"hintHoldMs": 3001}, {"hintHoldMs": "0"}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_link_settings_are_named_choices(self):
        lab = RenderOwner.lab_from({"mode": "gpu-tail", "linkCongestion": "bbr", "linkUrgentStream": True})
        self.assertEqual((lab["linkCongestion"], lab["linkUrgentStream"]), ("bbr", True))
        self.assertEqual(RenderOwner.lab_from({"mode": "cpu", "linkCongestion": "new-reno"})["linkCongestion"], "new-reno")
        for config in ({"linkCongestion": "reno"}, {"linkCongestion": None}, {"linkCongestion": "BBR"},
                       {"linkUrgentStream": 1}, {"linkUrgentStream": "1"}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_tile_history_is_a_switch_of_the_gpu_display(self):
        for history in (False, True):
            self.assertIs(RenderOwner.lab_from({"mode": "gpu-tail", "tileHistory": history})["tileHistory"], history)
        self.assertIs(RenderOwner.lab_from({"mode": "cpu", "tileHistory": False})["tileHistory"], False)
        self.assertIs(RenderOwner.lab_from({"mode": "gpu-tail"})["tileHistory"], False)
        for config in ({"mode": "cpu", "tileHistory": True}, {"tileHistory": True}, {"mode": "gpu-tail", "tileHistory": 1},
                       {"mode": "gpu-tail", "tileHistory": 0}, {"mode": "gpu-tail", "tileHistory": "1"},
                       {"mode": "gpu-tail", "tileHistory": "true"}, {"mode": "gpu-tail", "tileHistory": None}):
            with self.subTest(config=config), self.assertRaises(AssertionError):
                RenderOwner.lab_from(config)

    def test_frame_size_is_one_of_two_names_and_recorded_only_when_not_the_default(self):
        self.assertEqual(RenderOwner.frame_from({}), "1280x720")
        self.assertEqual(RenderOwner.frame_from({"frameSize": "1280x720"}), "1280x720")
        self.assertEqual(RenderOwner.frame_from({"frameSize": "1920x1080"}), "1920x1080")
        for value in ("1920\u00d71080", "1920X1080", " 1920x1080", "1024x768", "3840x2160", "", "auto", 1920, None, True,
                      ["1920x1080"], {"width": 1920, "height": 1080}):
            with self.subTest(value=value), self.assertRaisesRegex(AssertionError, "frameSize must be 1280x720 or 1920x1080"):
                RenderOwner.frame_from({"frameSize": value})
        owner = RenderOwner.__new__(RenderOwner)
        owner.frame = "1280x720"
        self.assertEqual(owner.frame_record(), {})
        owner.frame = "1920x1080"
        self.assertEqual(owner.frame_record(), {"frameSize": "1920x1080"})

    def test_larger_frame_rejects_the_workloads_and_traces_bound_to_the_default_size(self):
        for extra in ({"stockGpuWorkloads": True}, {"stockGpuWorkloads": True, "stockGpuTrace": True}, {"nativeDamageTrace": True}):
            with self.subTest(extra=extra):
                with self.assertRaisesRegex(AssertionError, "frameSize 1920x1080 cannot mix with " + ", ".join(extra) + r" \(1280x720 only\)"):
                    RenderOwner.frame_from({"frameSize": "1920x1080", **extra})
                self.assertEqual(RenderOwner.frame_from(extra), "1280x720")
                self.assertEqual(RenderOwner.frame_from({"frameSize": "1280x720", **extra}), "1280x720")
        for extra in ({"heavyWorkloads": True}, {"captureTimings": True}, {"damageReadback": True, "damageAnalysis": True},
                      {"mode": "gpu-tail", "customChromium": {"sha256": "a" * 64}},
                      {"stockGpuWorkloads": False, "stockGpuTrace": False, "nativeDamageTrace": False}):
            with self.subTest(extra=extra):
                self.assertEqual(RenderOwner.frame_from({"frameSize": "1920x1080", **extra}), "1920x1080")
        # A malformed flag is still refused as a flag, whatever the frame size.
        with self.assertRaisesRegex(AssertionError, "Experimental flags must be booleans"):
            RenderOwner.frame_from({"frameSize": "1920x1080", "stockGpuWorkloads": 1})

    def test_pixel_capture_grabs_exactly_the_owner_frame_and_takes_no_size_from_the_request(self):
        for size, (width, height) in RenderOwner.FRAME_SIZES.items():
            with self.subTest(size=size):
                owner = Mock(frame=size, FRAME_SIZES=RenderOwner.FRAME_SIZES, containers={"browser": "a" * 64})
                with patch("run.subprocess.run", return_value=Mock(stdout=bytes(width * height * 4))) as run:
                    encoded = RenderServer.dispatch(owner, None, {"id": 1, "op": "pixels"})
                command = run.call_args.args[0]
                self.assertEqual(command[command.index("-video_size") + 1], size)
                self.assertEqual(len(base64.b64decode(encoded)), width * height * 4)
                owner.owned.assert_called_once_with("browser")
                other = 1280 * 720 * 4 if size == "1920x1080" else 1920 * 1080 * 4
                with patch("run.subprocess.run", return_value=Mock(stdout=bytes(other))), self.assertRaises(AssertionError):
                    RenderServer.dispatch(owner, None, {"id": 2, "op": "pixels"})
                with patch("run.subprocess.run") as run, self.assertRaises(AssertionError):
                    RenderServer.dispatch(owner, None, {"id": 3, "op": "pixels", "frameSize": "1920x1080"})
                run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
