#!/usr/bin/env python3
"""Owned, network-free Xorg ABI/geometry/Present checks; never claims GPU speed."""

import argparse
import json
import re
import subprocess
import time
import uuid


class DisplayCheck:
    LABEL = "io.browserpane.test.gpu-dummy"

    def __init__(self, image, environment=()):
        self.token = uuid.uuid4().hex
        self.environment = [item for value in environment for item in ("--env", value)]
        self.image = self.docker("image", "inspect", image, "--format", "{{.Id}}")
        self.container = None

    @staticmethod
    def docker(*args, check=True, timeout=30):
        result = subprocess.run(["docker", *args], capture_output=True, text=True, timeout=timeout)
        if check and result.returncode:
            raise RuntimeError(result.stderr[-5000:])
        return result.stdout.strip() if check else result

    def owned(self):
        info = json.loads(self.docker("inspect", self.container))[0]
        assert info["Id"] == self.container
        assert info["Config"]["Labels"].get(self.LABEL) == self.token
        assert info["Image"] == self.image and info["Config"]["User"] == "10000:10000"
        assert info["HostConfig"]["NetworkMode"] == "none" and not info["HostConfig"]["PortBindings"]
        assert not info["HostConfig"]["Devices"] and not info["Mounts"]
        assert not info["HostConfig"]["Privileged"] and not info["HostConfig"]["CapAdd"]
        assert info["HostConfig"]["CapDrop"] == ["ALL"]
        assert info["HostConfig"]["SecurityOpt"] in (["no-new-privileges:true"], ["no-new-privileges"])
        return info

    def start(self):
        self.container = self.docker("create", "--name", "bph-dummy-check-" + self.token,
            "--label", self.LABEL + "=" + self.token, "--network", "none", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--memory", "512m", "--pids-limit", "64",
            "--shm-size", "64m", *self.environment, self.image)
        self.owned()
        self.docker("start", self.container)

    def ready(self):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            assert self.owned()["State"]["Running"], self.docker("logs", "--tail", "40", self.container, check=False).stderr
            if self.docker("exec", self.container, "timeout", "2", "xdpyinfo", check=False, timeout=5).returncode == 0:
                return
            time.sleep(0.1)
        raise AssertionError("Xorg readiness deadline")

    def current_mode(self):
        """Name and refresh of the mode xrandr marks as current."""
        listing = self.docker("exec", self.container, "xrandr", "--query")
        modes = re.findall(r"^ +(\S+) +(\d+\.\d+)\*", listing, re.MULTILINE)
        assert len(modes) == 1, listing
        return modes[0]

    def verify(self, refresh=None, hold=None):
        self.ready()
        log = self.docker("exec", self.container, "cat", "/tmp/Xorg.log")
        assert "BPANE_TEST_SOFTWARE_ONLY" in log and "BPANE_V3D_EGL_READY" not in log
        # The fixture has no lease consumer, so pacing only changes when a tick may start.
        assert ("BPANE_PRESENT_PACING_READY hold_ms=%s park_after=4" % hold in log) == (hold is not None)
        assert ("BPANE_PRESENT_PACING" in log) == (hold is not None)
        advertised = refresh is not None
        assert ("BPANE_GPU_REFRESH advertised_hz=%s present_clock_hz=60" % refresh in log) == advertised
        assert self.current_mode() == ("1280x720", "%d.00" % (refresh or 60))
        output = self.docker("exec", self.container, "timeout", "15", "bpane-display-probe", timeout=20)
        # The probe ends on its own 60 Hz 1280x720 mode. With an override the driver
        # reports its retimed copy instead, which is what a client reads its rate from.
        expected = ("1280x720@%d" % refresh, "%d.00" % refresh) if advertised else ("probe-1280x720", "60.00")
        assert self.current_mode() == expected
        assert "getimage=passed mit_shm=passed present=passed" in output, output
        assert "live_window_resize=passed overlap_scroll=passed rejected_resize_unchanged=passed" in output, output
        return self.restart_clean(output)

    def xrandr(self, *args):
        return self.docker("exec", self.container, "xrandr", *args)

    # X key numbers as the browser side injects them (Linux evdev number plus 8) and the key each must be.
    KEYS = {24: "q", 36: "Return", 104: "KP_Enter", 105: "Control_R", 106: "KP_Divide", 108: "Alt_R", 110: "Home",
            111: "Up", 112: "Prior", 113: "Left", 114: "Right", 115: "End", 116: "Down", 117: "Next",
            118: "Insert", 119: "Delete", 133: "Super_L", 134: "Super_R"}

    def verify_keymap(self):
        """The display's start-up step gives a device-less Xorg the key numbering the browser side sends."""
        self.ready()
        self.docker("exec", self.container, "bash", "/app/gpu-keymap.sh")
        listing = self.docker("exec", self.container, "xmodmap", "-pke")
        found = dict(re.findall(r"^keycode +(\d+) = (\S+)", listing, re.MULTILINE))
        wrong = {code: found.get(str(code)) for code, key in self.KEYS.items() if found.get(str(code)) != key}
        assert not wrong, wrong
        # The step is run at every start: a second run on the same server changes nothing and passes.
        self.docker("exec", self.container, "bash", "/app/gpu-keymap.sh")
        assert self.docker("exec", self.container, "xmodmap", "-pke") == listing

    def verify_auto(self):
        """`auto`: every mode is the driver's copy, at 60 Hz up to 1280x720 pixels and 30 Hz above."""
        self.ready()
        log = self.docker("exec", self.container, "cat", "/tmp/Xorg.log")
        assert "BPANE_TEST_SOFTWARE_ONLY" in log and "BPANE_PRESENT_PACING" not in log
        assert ("BPANE_GPU_REFRESH advertised_hz=auto full_rate_max_pixels=921600 large_mode_hz=30 "
                "present_clock_hz=60") in log
        assert self.current_mode() == ("1280x720", "60.00")
        output = self.docker("exec", self.container, "timeout", "15", "bpane-display-probe", timeout=20)
        assert "getimage=passed mit_shm=passed present=passed" in output, output
        assert self.current_mode() == ("1280x720@60", "60.00")
        # Client modes at 60 Hz, as a supervisor or viewer resize requests them.
        for name, clock, width, height in (("bph-1920x1080", "124.416", 1920, 1080),
                                           ("bph-1280x720", "55.296", 1280, 720)):
            self.xrandr("--newmode", name, clock, *(str(width),) * 4, *(str(height),) * 4)
            self.xrandr("--addmode", "DUMMY0", name)
        self.xrandr("--output", "DUMMY0", "--mode", "bph-1920x1080")
        assert self.current_mode() == ("1920x1080@30", "30.00")
        self.xrandr("--output", "DUMMY0", "--mode", "bph-1280x720")
        assert self.current_mode() == ("1280x720@60", "60.00")
        return self.restart_clean(output)

    def restart_clean(self, output):
        assert not self.owned()["State"]["OOMKilled"]
        self.docker("stop", "--time", "5", self.container)
        if self.owned()["State"]["ExitCode"] != 0:
            logs = self.docker("logs", "--tail", "100", self.container, check=False)
            raise AssertionError("Unclean Xorg shutdown: " + (logs.stdout + logs.stderr)[-12000:])
        self.docker("start", self.container)
        self.ready()
        assert "current 1280 x 720" in self.docker("exec", self.container, "xrandr", "--query")
        return output

    def reject(self, marker="BPANE_GPU_INIT_FAILED"):
        code = self.docker("wait", self.container, timeout=15)
        assert code != "0"
        # Read stopped-container log without modifying it or a host path.
        log = self.docker("logs", self.container, check=False)
        assert marker in log.stdout + log.stderr

    def close(self):
        if self.container:
            self.owned()
            self.docker("rm", "--force", self.container)


def main():
    if not __debug__:
        raise RuntimeError("Run without Python -O: this protocol oracle requires assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--software-image", required=True)
    parser.add_argument("--gpu-image", required=True)
    args = parser.parse_args()
    software, pacing = args.software_image, "BPANE_GPU_PRESENT_PACING="
    runs = ((software, (), lambda check: print(check.verify())),
            (args.gpu_image, (), DisplayCheck.reject),
            (software, (), DisplayCheck.verify_keymap),
            (software, ("BPANE_GPU_REFRESH_HZ=30",), lambda check: check.verify(refresh=30)),
            (software, ("BPANE_GPU_REFRESH_HZ=61",), lambda check: check.reject("BPANE_GPU_REFRESH_INVALID")),
            (software, ("BPANE_GPU_REFRESH_HZ=auto",), DisplayCheck.verify_auto),
            (software, ("BPANE_GPU_REFRESH_HZ=Auto",), lambda check: check.reject("BPANE_GPU_REFRESH_INVALID")),
            (software, (pacing + "1", "BPANE_GPU_PRESENT_HOLD_MS=250"), lambda check: check.verify(hold=250)),
            # Switched off, the hold time is not read at all.
            (software, (pacing + "0", "BPANE_GPU_PRESENT_HOLD_MS=junk"), DisplayCheck.verify),
            (software, (pacing + "yes",), lambda check: check.reject("BPANE_PRESENT_PACING_INVALID")),
            (software, (pacing + "1", "BPANE_GPU_PRESENT_HOLD_MS=5"), lambda check: check.reject("BPANE_PRESENT_PACING_INVALID")))
    for image, environment, action in runs:
        check = DisplayCheck(image, environment)
        try:
            check.start()
            action(check)
        finally:
            check.close()
    print(json.dumps({"passed": True, "realXorgSoftwareFixture": True, "hardwareMissingFailsClosed": True,
                      "advertisedRefreshOverride": True, "advertisedRefreshBySize": True,
                      "invalidRefreshFailsClosed": True,
                      "evdevKeyMap": True,
                      "presentPacingWithoutConsumer": True, "invalidPresentPacingFailsClosed": True,
                      "scope": "No DRM, Pi, browser profile or hardware performance qualification"}))


if __name__ == "__main__":
    main()
