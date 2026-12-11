"""Finite disposable browser/display ownership. Requires explicit LAN approval."""
import json
import re
from pathlib import Path
import socket
import stat
import subprocess
import time
import uuid
from firewall import PilotFirewall
from custom_chromium import CustomChromium
from stock_trace import StockTrace


class RenderOwner:
    LABEL = "io.browserpane.render-pilot"

    def __init__(self, config):
        assert config["allowLan"] is True and config["mode"] in ("cpu", "gpu-tail")
        self.features = self.features_from(config)
        self.lab = self.lab_from(config)
        self.frame = self.frame_from(config)
        self.custom_chromium = CustomChromium.parse(config)
        self.config, self.token = config, str(uuid.uuid4())
        self.stock_trace = StockTrace(self)
        self.prefix = "bph-render-" + self.token
        self.code = Path(__file__).resolve().parent
        assert self.code.parent.stat().st_mode & 0o077 == 0
        self.containers, self.network, self.volume = {}, None, None
        self.expected = {}
        self.images = {}
        for role in ("browser", "display"):
            assert re.fullmatch(r"sha256:[a-f0-9]{64}", config[role + "Image"]), "Immutable image ID required"
            image = self.inspect("image", config[role + "Image"])
            assert image["Architecture"] == "arm64" and image["Config"]["User"] == "10000:10000"
            self.images[role] = image["Id"]
        self.devices = []
        for kind, driver in (("render", "v3d"), ("display", "vc4-drm")):
            path = Path(config[kind + "Device"]).resolve(strict=True)
            assert stat.S_ISCHR(path.stat().st_mode)
            assert Path("/sys/class/drm", path.name, "device/driver").resolve().name == driver, "Unexpected " + kind + " driver"
            self.devices.append((str(path), "/dev/bpane-" + kind, str(path.stat().st_gid)))
        self.firewall = PilotFirewall(self.token, config["hostIp"], config["clientIp"], config["tcpPort"], config["udpPort"])
        self.original = self.inventory()
        self.firewall_before = self.firewall.command("-S", "DOCKER-USER").stdout
        self.input_before = self.firewall.command("-S", "INPUT").stdout
        self.record = {"token": self.token, "mode": config["mode"], "images": self.images, "containers": self.containers,
                       "features": self.features, "lab": self.lab,
                       "customChromium": self.custom_chromium,
                       "expected": self.expected, "originalServices": self.original,
                       "firewallBefore": self.firewall_before, "inputBefore": self.input_before,
                       "network": None, "socketVolume": None, "firewallChain": self.firewall.chain, "cleaned": False,
                       **self.frame_record()}

    @staticmethod
    def features_from(config):
        features = {key: config.get(key, False) for key in ("damageReadback", "damageAnalysis", "captureTimings", "nativeDamageTrace", "stockGpuTrace", "stockGpuWorkloads", "heavyWorkloads", "videoWorkload")}
        assert all(type(value) is bool for value in features.values()), "Experimental flags must be booleans"
        assert not (features["stockGpuTrace"] and (features["nativeDamageTrace"] or config.get("customChromium"))), "Stock trace cannot mix with custom/native trace"
        assert not features["stockGpuTrace"] or features["stockGpuWorkloads"], "Stock trace requires bounded stock workloads"
        # Heavy phases are not traced, and one timing line per captured frame could outgrow the bounded log reply.
        assert not (features["heavyWorkloads"] and (features["nativeDamageTrace"] or features["stockGpuTrace"] or features["captureTimings"])), \
            "Heavy workloads cannot mix with tracing or capture timing logs"
        # The video plays for half a minute: as long as a trace may last, and capture timings would log every frame of it.
        assert not (features["videoWorkload"] and (features["nativeDamageTrace"] or features["stockGpuTrace"] or features["captureTimings"])), \
            "The video workload cannot mix with tracing or capture timing logs"
        return features

    # The remote frame the viewer selects and the pixel oracle captures in full.
    FRAME_SIZES = {"1280x720": (1280, 720), "1920x1080": (1920, 1080)}

    @classmethod
    def frame_from(cls, config):
        size, features = config.get("frameSize", "1280x720"), cls.features_from(config)
        assert type(size) is str and size in cls.FRAME_SIZES, "frameSize must be 1280x720 or 1920x1080"
        # Their workloads, traces and summaries assert 1280x720 geometry and are not generalised.
        bound = [key for key in ("stockGpuWorkloads", "stockGpuTrace", "nativeDamageTrace") if features[key]]
        assert size == "1280x720" or not bound, "frameSize " + size + " cannot mix with " + ", ".join(bound) + " (1280x720 only)"
        return size

    def frame_record(self):
        # Named only when it is not the default, so a default run's records stay as they were.
        return {} if self.frame == "1280x720" else {"frameSize": self.frame}

    # Rendering experiments for a matched A/B: none of these touches the sandbox, the
    # X11 backend, the GL backend or what the GPU readiness check requires.
    LAB_FLAGS = (r"--gpu-rasterization-msaa-sample-count=(0|2|4|8)", r"--num-raster-threads=[1-4]",
                 r"--default-tile-(width|height)=(256|384|512|1024)", r"--enable-zero-copy",
                 r"--enable-native-gpu-memory-buffers",
                 r"--gpu-(program|disk)-cache-size-kb=(16384|32768|65536)")

    @classmethod
    def lab_from(cls, config):
        flags, shares, nice = config.get("chromiumFlags", []), config.get("cpuShares", 128), config.get("niceLimit", False)
        refresh = config.get("refreshHz", 60)
        pacing, hold = config.get("presentPacing", "off"), config.get("presentHoldMs", 100)
        variant = config.get("tailVariant", "lean")
        warm = config.get("keepWarmMs", 0)
        window = config.get("ackWindow", 1)
        history = config.get("tileHistory", False)
        codec, group = config.get("tileCodec", "zstd"), config.get("tileGroup", False)
        congestion, urgent = config.get("linkCongestion", "cubic"), config.get("linkUrgentStream", False)
        tabs, pause, rest = config.get("backgroundTabs", "throttle"), config.get("pauseHiddenViewers", False), config.get("idleSuspendS", 0)
        video_stats, hint_hold = config.get("videoStats", False), config.get("hintHoldMs", 0)
        assert type(flags) is list and len(flags) <= 8 and all(type(flag) is str for flag in flags), "Chromium flags must be a short list"
        assert all(any(re.fullmatch(pattern, flag) for pattern in cls.LAB_FLAGS) for flag in flags), "Unqualified Chromium flag"
        assert len({flag.split("=")[0] for flag in flags}) == len(flags), "Repeated Chromium flag"
        assert type(shares) is int and shares in (128, 512, 1024), "CPU shares must be 128, 512 or 1024"
        assert type(nice) is bool, "niceLimit must be a boolean"
        # The custom display advertises this rate to Chromium, or with "auto" one by the mode's size; the CPU display has no such setting.
        assert refresh == "auto" or (type(refresh) is int and 10 <= refresh <= 60), "refreshHz must be auto or a whole rate from 10 to 60"
        assert refresh == 60 or config.get("mode") == "gpu-tail", "refreshHz needs the gpu-tail display"
        # "vsync" only keeps Chromium's swap interval; "paced" also lets the display hold frames for the worker.
        assert pacing in ("off", "vsync", "paced"), "presentPacing must be off, vsync or paced"
        assert pacing == "off" or config.get("mode") == "gpu-tail", "presentPacing needs the gpu-tail display"
        assert type(hold) is int and 20 <= hold <= 500, "presentHoldMs must be a whole number from 20 to 500"
        assert hold == 100 or pacing == "paced", "presentHoldMs needs presentPacing paced"
        # The worker's stage list; every variant must emit the same bytes.
        assert variant in ("lean", "base", "split", "dense"), "tailVariant must be lean, base, split or dense"
        assert variant == "lean" or config.get("mode") == "gpu-tail", "tailVariant needs the gpu-tail display"
        # How long the worker keeps the GPU from suspending after a capture.
        assert type(warm) is int and 0 <= warm <= 60000, "keepWarmMs must be a whole number from 0 to 60000"
        assert warm == 0 or config.get("mode") == "gpu-tail", "keepWarmMs needs the gpu-tail display"
        # Tile batches the worker may have unacknowledged; 2 to 4 let it encode and send ahead of that many ACKs less one.
        assert type(window) is int and window in (1, 2, 3, 4), "ackWindow must be 1, 2, 3 or 4"
        assert window == 1 or config.get("mode") == "gpu-tail", "ackWindow needs the gpu-tail display"
        # Whether the worker keeps the tiles that leave the screen, to send them as cache references later.
        assert type(history) is bool, "tileHistory must be a boolean"
        assert not history or config.get("mode") == "gpu-tail", "tileHistory needs the gpu-tail display"
        # The CPU host's tile codec; the GPU worker always writes QOI. Groups compress a batch's tiles together in either mode.
        assert codec in ("zstd", "qoi"), "tileCodec must be zstd or qoi"
        assert codec == "zstd" or config.get("mode") == "cpu", "tileCodec needs the cpu mode"
        # true is `zstd` (the GPU worker's dense tiles stay outside groups), "all" is `zstd-all`.
        assert type(group) is bool or group == "all", "tileGroup must be a boolean or all"
        # The gateway's link settings towards the viewer, in either mode.
        assert congestion in ("cubic", "bbr", "new-reno"), "linkCongestion must be cubic, bbr or new-reno"
        assert type(urgent) is bool, "linkUrgentStream must be a boolean"
        # What tabs the MCP engine is not working in do while it is attached.
        assert tabs in ("throttle", "run"), "backgroundTabs must be throttle or run"
        # Whether the gateway stops the picture for viewers that say they are hidden.
        assert type(pause) is bool, "pauseHiddenViewers must be a boolean"
        # Seconds without a present viewer or tool call after which the browser rests; 0 never rests.
        assert type(rest) is int and (rest == 0 or 10 <= rest <= 120), "idleSuspendS must be 0 or a whole number from 10 to 120"
        # Per-minute counts of the video hint path, and how long a busy page's last video hint is repeated.
        assert type(video_stats) is bool, "videoStats must be a boolean"
        assert type(hint_hold) is int and 0 <= hint_hold <= 3000, "hintHoldMs must be a whole number from 0 to 3000"
        return {"backgroundTabs": tabs, "pauseHiddenViewers": pause, "idleSuspendS": rest, "videoStats": video_stats, "hintHoldMs": hint_hold,
                **cls.rendering_lab(flags, shares, nice, refresh, pacing, hold, variant, warm, window, history, codec, group, congestion, urgent)}

    @staticmethod
    def rendering_lab(flags, shares, nice, refresh, pacing, hold, variant, warm, window, history, codec, group, congestion, urgent):
        return {"chromiumFlags": flags, "cpuShares": shares, "niceLimit": nice, "refreshHz": refresh,
                "presentPacing": pacing, "presentHoldMs": hold, "tailVariant": variant, "keepWarmMs": warm,
                "ackWindow": window, "tileHistory": history, "tileCodec": codec, "tileGroup": group,
                "linkCongestion": congestion, "linkUrgentStream": urgent}

    @staticmethod
    def docker(*args, timeout=20):
        result = subprocess.run(["docker", *args], text=True, capture_output=True, timeout=timeout)
        if result.returncode:
            raise RuntimeError("Docker " + args[0] + " failed: " + result.stderr[-2000:])
        return result.stdout.strip()

    def inspect(self, kind, target):
        return json.loads(self.docker(kind, "inspect", target))[0]

    def inventory(self):
        entries = [self.inspect("container", value) for value in self.docker("ps", "-q").splitlines()]
        return {v["Id"]: [v["Image"], v["State"]["StartedAt"], v["RestartCount"]] for v in entries
                if (v["Config"]["Labels"] or {}).get(self.LABEL) != self.token}

    def save(self):
        # Private parent, fixed run-specific file; no profile/page content.
        path = self.code.parent / ("owner-" + self.token + ".json")
        with path.open("w") as stream:
            json.dump(self.record, stream, indent=2)

    def owned(self, role):
        item = self.inspect("container", self.containers[role])
        expected = self.expected[role]
        assert item["Id"] == self.containers[role] and item["Image"] == expected["image"]
        assert item["Config"]["User"] == "10000:10000" and item["Config"]["Labels"][self.LABEL] == self.token
        # Freeze the exact inspected boundary at creation, after checking safety.
        changed = [key for key in item["HostConfig"].keys() | expected["host"].keys() if self.host_value(key, item["HostConfig"].get(key))
                   != self.host_value(key, expected["host"].get(key))]
        assert not changed, "Container boundary changed: " + ",".join(changed)
        assert item["Mounts"] == expected["mounts"], "Container mounts changed"
        return item

    @staticmethod
    def host_value(key, value):
        # Docker materializes an omitted nullable bool as false when starting.
        # Both retain the OOM killer. A true value is NEVER normalized away.
        return False if key == "OomKillDisable" and value is None else value

    def create(self, role, args):
        image = self.images[role]
        identifier = self.docker("create", "--name", self.prefix + "-" + role, "--label", self.LABEL + "=" + self.token,
            "--restart=no", "--user=10000:10000", "--cap-drop=ALL", "--security-opt=no-new-privileges:true",
            "--cpu-shares=" + str(self.lab["cpuShares"]), "--log-opt=max-size=5m", "--log-opt=max-file=2", *args, image)
        self.containers[role] = identifier
        info = self.inspect("container", identifier)
        host = info["HostConfig"]
        # Record the exact object returned by our create before validation, so a
        # rejected, never-started object can still be cleaned up by immutable ID.
        self.expected[role] = {"image": image, "host": host, "mounts": info["Mounts"]}
        self.save()
        assert not host["Privileged"] and not host["CapAdd"] and host["CapDrop"] == ["ALL"]
        assert host["RestartPolicy"]["Name"] == "no" and host["NetworkMode"] != "host"
        assert not host["PidMode"] and host["Memory"] > 0 and host["PidsLimit"] > 0
        assert host["CpuQuota"] == 0 and host["NanoCpus"] == 0 and host["CpuShares"] == self.lab["cpuShares"]
        # RLIMIT_NICE 28 lets a process ask for nice -8 without any capability.
        nice = [{"Name": "nice", "Hard": 28, "Soft": 28}] if role == "browser" and self.lab["niceLimit"] else []
        assert (host["Ulimits"] or []) == nice
        if role == "display":
            assert not host["PortBindings"] and host["NetworkMode"] == "none"
        else:
            assert host["PortBindings"] == {
                "8443/tcp": [{"HostIp": self.config["hostIp"], "HostPort": str(self.config["tcpPort"])}],
                "4433/udp": [{"HostIp": self.config["hostIp"], "HostPort": str(self.config["udpPort"])}]}
        display_memory = 768 if self.config["mode"] == "gpu-tail" else 256
        assert host["Memory"] == (display_memory if role == "display" else 1536) * 1048576
        assert host["PidsLimit"] == (128 if role == "display" else 512)
        assert "no-new-privileges:true" in host["SecurityOpt"]
        allowed = {}
        if role == "browser":
            allowed["/pilot"] = ("bind", str(self.code), False)
            assert host["NetworkMode"] == self.network
        if self.config["mode"] == "gpu-tail":
            allowed["/dev/dri"] = ("bind", "/dev/dri", False)
            allowed["/tmp/.X11-unix"] = ("volume", self.volume, True)
        mounts = {m["Destination"]: (m["Type"], m.get("Name") if m["Type"] == "volume" else m["Source"], m["RW"])
                  for m in info["Mounts"] if m["Type"] != "tmpfs"}
        assert mounts == allowed, "Unexpected persistent/bind mount"
        devices = [{"PathOnHost": s, "PathInContainer": a, "CgroupPermissions": "rw"} for s, a, _ in self.devices]
        assert (host["Devices"] or []) == (devices if self.config["mode"] == "gpu-tail" else [])
        self.owned(role)
        self.save()
        self.docker("start", identifier)

    def gpu(self):
        args = ["--mount=type=bind,src=/dev/dri,dst=/dev/dri,readonly"]
        for source, alias, group in self.devices:
            args += ["--device", source + ":" + alias + ":rw", "--group-add", group]
        return args

    def ready(self, role):
        deadline = time.monotonic() + 150
        while time.monotonic() < deadline:
            state = self.owned(role)["State"]
            assert state["Running"] and not state["OOMKilled"], role + " exited/OOM"
            if state.get("Health", {}).get("Status") == "healthy":
                return
            self.pressure()
            time.sleep(0.5)
        raise RuntimeError(role + " readiness deadline")

    @staticmethod
    def pressure():
        memory = dict(line.split(":", 1) for line in Path("/proc/meminfo").read_text().splitlines())
        value = {"availableMiB": int(memory["MemAvailable"].split()[0]) / 1024,
                 "temperatureC": int(Path("/sys/class/thermal/thermal_zone0/temp").read_text()) / 1000,
                 "load1": float(Path("/proc/loadavg").read_text().split()[0])}
        assert value["availableMiB"] >= 1024 and value["temperatureC"] < 78, "Host pressure stop"
        return value

    def start(self):
        self.record["hostBefore"] = self.pressure()
        self.firewall.command("-C", "FORWARD", "-j", "DOCKER-USER")
        for kind, port in ((socket.SOCK_STREAM, self.config["tcpPort"]), (socket.SOCK_DGRAM, self.config["udpPort"])):
            with socket.socket(socket.AF_INET, kind) as probe:
                probe.bind((self.config["hostIp"], port))  # Refuse an occupied endpoint, never replace it.
        self.save()
        self.firewall.install()  # Source restriction exists BEFORE publishing.
        self.network = self.docker("network", "create", "--label", self.LABEL + "=" + self.token, self.prefix)
        self.record["network"] = self.network
        network = self.inspect("network", self.network)
        assert network["Driver"] == "bridge" and not network["EnableIPv6"]
        assert not network["Containers"] and not network["Options"]
        self.firewall.isolate_bridge("br-" + self.network[:12])
        self.save()
        config = self.config
        extra = []
        if config["mode"] == "gpu-tail":
            self.volume = self.docker("volume", "create", "--label", self.LABEL + "=" + self.token, self.prefix + "-x11")
            self.record["socketVolume"] = self.volume
            display_memory = "768m" if config["mode"] == "gpu-tail" else "256m"
            self.create("display", ["--network=none", "--ipc=shareable", "--shm-size=256m", "--memory=" + display_memory, "--memory-swap=" + display_memory, "--pids-limit=128",
                "--tmpfs=/tmp:size=128m,mode=1777,nosuid,nodev", *self.gpu(), "--mount", "type=volume,src=" + self.volume + ",dst=/tmp/.X11-unix",
                "-e", "BPANE_GPU_REFRESH_HZ=" + str(self.lab["refreshHz"]),
                "-e", "BPANE_GPU_PRESENT_PACING=" + str(int(self.lab["presentPacing"] == "paced")),
                "-e", "BPANE_GPU_PRESENT_HOLD_MS=" + str(self.lab["presentHoldMs"]),
                "-e", "BPANE_GPU_TAIL_VARIANT=" + self.lab["tailVariant"],
                "-e", "BPANE_GPU_KEEP_WARM_MS=" + str(self.lab["keepWarmMs"]),
                "-e", "BPANE_GPU_ACK_WINDOW=" + str(self.lab["ackWindow"]),
                "-e", "BPANE_GPU_TILE_HISTORY=" + str(int(self.lab["tileHistory"])),
                "-e", "BPANE_VIDEO_STATS=" + str(int(self.lab["videoStats"]))])
            self.ready("display")
            extra = [*self.gpu(), "--ipc=container:" + self.containers["display"], "--mount", "type=volume,src=" + self.volume + ",dst=/tmp/.X11-unix"]
        else:
            extra = ["--shm-size=256m"]
        self.create("browser", ["--network", self.network, "--memory=1536m", "--memory-swap=1536m", "--pids-limit=512",
            *(["--ulimit", "nice=28:28"] if self.lab["niceLimit"] else []),
            "--security-opt", "seccomp=" + str(self.code / "chromium-seccomp.json"),
            "--tmpfs=/tmp:size=768m,mode=1777,nosuid,nodev", "--tmpfs=/data:size=256m,uid=10000,gid=10000,mode=0700",
            "--tmpfs=/shared:size=128m,uid=10000,gid=10000,mode=0700", *extra,
            "--mount", "type=bind,src=" + str(self.code) + ",dst=/pilot,readonly",
            "--publish", config["hostIp"] + ":" + str(config["tcpPort"]) + ":8443/tcp",
            "--publish", config["hostIp"] + ":" + str(config["udpPort"]) + ":4433/udp",
            "--env-file", str(self.code / "host-runtime.env"),
            "--dns=127.0.0.1",
            "-e", "VIEWER_ORIGIN=https://" + config["hostIp"] + ":" + str(config["tcpPort"]),
            "-e", "GATEWAY_URL=https://" + config["hostIp"] + ":" + str(config["udpPort"]),
            "-e", "BPANE_GPU_MODE=" + ("cpu" if config["mode"] == "cpu" else "v3d"),
            "-e", "BPANE_X11_BACKEND=" + {"cpu": "dummy", "gpu-tail": "gpu-dummy"}[config["mode"]],
            "-e", "BPANE_GPU_TAIL=" + str(int(config["mode"] == "gpu-tail")),
            "-e", "BPANE_GPU_PRESENT_PACING=" + str(int(self.lab["presentPacing"] != "off")),
            # A measurement must fail on a stalled GPU device, never continue in software rendering.
            "-e", "BPANE_GPU_STALL_FALLBACK=0",
            "-e", "BPANE_TILE_CODEC=" + self.lab["tileCodec"],
            "-e", "BPANE_TILE_GROUP=" + {False: "off", True: "zstd", "all": "zstd-all"}[self.lab["tileGroup"]],
            "-e", "BPANE_GATEWAY_QUIC_CONGESTION=" + self.lab["linkCongestion"],
            "-e", "BPANE_GATEWAY_QUIC_URGENT_STREAM=" + str(int(self.lab["linkUrgentStream"])),
            "-e", "BPANE_BACKGROUND_TABS=" + self.lab["backgroundTabs"],
            "-e", "BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS=" + str(int(self.lab["pauseHiddenViewers"])),
            "-e", "BPANE_IDLE_SUSPEND_AFTER_S=" + str(self.lab["idleSuspendS"]),
            "-e", "BPANE_VIDEO_STATS=" + str(int(self.lab["videoStats"])),
            "-e", "BPANE_CDP_HINT_HOLD_MS=" + str(self.lab["hintHoldMs"]),
            "-e", "BPANE_RENDER_PILOT=" + self.token, "-e", "BPANE_PIPELINE_TEST=1",
            "-e", "BPANE_STOCK_GPU_TRACE=" + str(int(self.features["stockGpuTrace"])),
            "-e", "BPANE_STOCK_GPU_WORKLOADS=" + str(int(self.features["stockGpuWorkloads"])),
            "-e", "BPANE_HEAVY_WORKLOADS=" + str(int(self.features["heavyWorkloads"])),
            "-e", "BPANE_VIDEO_WORKLOAD=" + str(int(self.features["videoWorkload"])),
            "-e", "BPANE_CAPTURE_TIMINGS=" + str(int(self.features["captureTimings"])),
            "-e", "BPANE_EXPERIMENTAL_DAMAGE_READBACK=" + str(int(self.features["damageReadback"])),
            "-e", "BPANE_EXPERIMENTAL_DAMAGE_ANALYSIS=" + str(int(self.features["damageAnalysis"])),
            "-e", "BPANE_DEVICE_SCALE=1", "-e", "BPANE_URL=about:blank", "-e", "RUST_LOG=warn",
            *CustomChromium.environment(self.custom_chromium),
            "-e", "BPANE_CHROMIUM_SANDBOX_MODE=strict", "-e", "BPANE_CHROMIUM_EXTRA_FLAGS=" + " ".join(["--disable-setuid-sandbox", *self.lab["chromiumFlags"]])])
        self.ready("browser")
        self.owned("browser")
        self.refuse_fallback()
        custom = CustomChromium.verify(self)
        self.docker("exec", "-d", self.containers["browser"], "node", "/pilot/proxy.ts")
        return {"token": self.token, "mode": config["mode"], "images": self.images,
                "features": self.features, "lab": self.lab,
                "customChromium": custom,
                "url": "https://" + config["hostIp"] + ":" + str(config["tcpPort"]) + "/browser/",
                **self.frame_record()}

    def refuse_fallback(self):
        # A healthy browser is not proof of the measured mode: an image started without the
        # setting above could be serving the CPU pipeline. Its start script leaves this marker.
        if self.config["mode"] == "gpu-tail":
            try:
                self.execute("test", "!", "-e", "/tmp/bpane/gpu-fallback")
            except RuntimeError as error:
                raise AssertionError("gpu-tail browser runs the software fallback; nothing was measured") from error

    def rest(self):
        # What the idle rest looks like from outside, without waking the browser: Docker's health verdict, the
        # health page (it ends in browser=resting while Chromium is frozen) and the controller's two log lines.
        assert self.lab["idleSuspendS"], "The rest check needs idleSuspendS"
        self.owned("browser")
        health = json.loads(self.docker("inspect", "--format", "{{json .State.Health.Status}}", self.containers["browser"]))
        page = subprocess.run(["docker", "exec", self.containers["browser"], "curl", "-sS", "--max-time", "3",
            "http://127.0.0.1:8090/healthz"], text=True, capture_output=True, timeout=10)
        logs = subprocess.run(["docker", "logs", "--tail=2000", self.containers["browser"]], text=True, capture_output=True, timeout=10, check=True)
        lines = [line[:300] for line in (logs.stdout + logs.stderr).splitlines() if "BPANE_BROWSER_SUSPENDED" in line or "BPANE_BROWSER_RESUMED" in line]
        return {"health": health, "healthz": page.stdout[-200:], "healthzExit": page.returncode,
                "suspended": sum("BPANE_BROWSER_SUSPENDED" in line for line in lines),
                "resumed": sum("BPANE_BROWSER_RESUMED" in line for line in lines), "lines": lines[-8:]}

    def execute(self, *args, timeout=20):
        self.owned("browser")
        return self.docker("exec", self.containers["browser"], *args, timeout=timeout)

    def close(self):
        errors = []
        try:
            if getattr(self, "stock_trace", None) is not None:
                self.stock_trace.close()
        except Exception as error:
            errors.append(str(error))
        for role in list(self.containers)[::-1]:
            try:
                self.owned(role)
                logs = subprocess.run(["docker", "logs", "--tail=500", self.containers[role]],
                    capture_output=True, timeout=10)
                # Synthetic, owned container only; retain bounded failure evidence
                # before --rm removes its logs. No production profile is mounted.
                evidence = (logs.stdout + logs.stderr)[-2 * 1024 * 1024:]
                with (self.code.parent / ("logs-" + self.token + "-" + role + ".log")).open("xb") as stream:
                    stream.write(evidence)
                self.docker("stop", "--time=40", self.containers[role], timeout=50)
                self.owned(role)
                self.docker("rm", self.containers[role])
            except Exception as error:
                errors.append(str(error))
        for kind, target in (("volume", self.volume), ("network", self.network)):
            if not target:
                continue
            try:
                assert self.inspect(kind, target)["Labels"][self.LABEL] == self.token
                self.docker(kind, "rm", target)
            except Exception as error:
                errors.append(str(error))
        try:
            # Keep source/egress restrictions if any owned workload could remain.
            assert not errors, "Cleanup incomplete; retaining test firewall rules"
            self.firewall.close()
            assert self.firewall.command("-S", "DOCKER-USER").stdout == self.firewall_before, "Firewall changed during pilot"
            assert self.firewall.command("-S", "INPUT").stdout == self.input_before, "Host input firewall changed during pilot"
            assert self.inventory() == self.original, "Pre-existing service changed during pilot"
        except Exception as error:
            errors.append(str(error))
        self.record["cleaned"], self.record["cleanupErrors"] = not errors, errors
        self.save()
        assert not errors, str(errors)
