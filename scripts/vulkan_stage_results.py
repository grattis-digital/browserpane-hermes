"""Strict parser for the tail stage timing diagnostic; attribution, never a frame rate."""
import re
from vulkan_lease_results import number

BACK = ("tail-qoi", "tail-scan", "tail-clear", "tail-pack")
FRONT = ("tail-motion", "tail-compare", "tail-classify")
# Every stage list the worker can run, the default first.
VARIANTS = (
    ("lean", FRONT + ("tail-segments", "tail-layout", "tail-emit")),
    ("base", ("tail-index", "tail-select", "tail-analyze") + BACK),
    ("split", FRONT + BACK),
    ("dense", ("tail-motion", "tail-compare", "tail-digest", "tail-encode", "tail-layout", "tail-emit")),
)
# (name, fixture of the acknowledged frame, fixture encoded, compared)
CASES = (("unchanged", 0, 0, True), ("small", 0, 1, True), ("scroll", 0, 4, True), ("noise", 0, 6, True),
         ("refresh", 0, 0, False), ("changed", 0, 11, True),
         ("tile-scroll", 12, 13, True), ("tile-scroll-back", 13, 12, True))
DIMENSIONS = ((1280, 720), (1365, 767), (1920, 1080))
DIGEST = re.compile(r"[0-9a-f]{16}")


def variant(entry, name, stages):
    """One variant's timings of one case: prefix, per-stage difference and total."""
    assert entry["name"] == name
    assert type(entry["outputBytes"]) is int and entry["outputBytes"] >= 10
    assert type(entry["outputDigest"]) is str and DIGEST.fullmatch(entry["outputDigest"])
    prefix = [number(value) for value in entry["prefixMs"]]
    assert len(prefix) == len(stages)
    # A prefix can measure shorter than the one before it; keep the sign.
    added = [prefix[0]] + [prefix[stage] - prefix[stage - 1] for stage in range(1, len(stages))]
    return {"totalMs": prefix[-1], "prefixMs": prefix, "addedMs": dict(zip(stages, added))}


def summary(result, *, software=False, validation=False):
    assert result["schema"] == 2 and result["mode"] == "vulkan-gpu-tail-stages"
    assert result["software"] is software and result["validation"] is validation
    assert (result["warmup"], result["rounds"]) == (2, 8) and result["validationErrors"] == 0
    assert [(entry["name"], tuple(entry["stages"])) for entry in result["variants"]] == list(VARIANTS)
    assert all(len(entry) == 2 for entry in result["variants"])
    assert len(result["cases"]) == len(CASES) * len(DIMENSIONS)
    cases = []
    for index, case in enumerate(result["cases"]):
        width, height = DIMENSIONS[index // len(CASES)]
        assert (case["width"], case["height"]) == (width, height)
        assert (case["name"], case["acknowledged"], case["scenario"], case["compared"]) == CASES[index % len(CASES)]
        for key in ("skipped", "fills", "refs", "qoi"):
            assert type(case[key]) is int and case[key] >= 0
        tiles = ((width + 63) // 64) * ((height + 63) // 64)
        assert sum(case[key] for key in ("skipped", "fills", "refs", "qoi")) == tiles
        assert type(case["scroll"]) is int and -64 <= case["scroll"] <= 64
        assert len(case["variants"]) == len(VARIANTS)
        timings = {name: variant(entry, name, stages) for entry, (name, stages) in zip(case["variants"], VARIANTS)}
        emitted = {(entry["outputBytes"], entry["outputDigest"]) for entry in case["variants"]}
        if case["name"] == "unchanged":
            assert case["skipped"] == tiles and case["variants"][0]["outputBytes"] == 10
        if case["name"] == "changed":
            # Every tile differs from the acknowledged frame and is encoded.
            assert case["qoi"] == tiles and case["scroll"] == 0
        if case["name"].startswith("tile-scroll"):
            # One tile under a static band: taken as a scroll, most tiles reused in place.
            assert case["scroll"] == (64 if case["name"] == "tile-scroll" else -64)
            assert case["skipped"] > case["qoi"] + case["refs"]
        cases.append({"width": width, "height": height, "name": case["name"], "identical": len(emitted) == 1,
                      "outputBytes": case["variants"][0]["outputBytes"],
                      "totalMs": {name: timing["totalMs"] for name, timing in timings.items()},
                      "addedMs": {name: timing["addedMs"] for name, timing in timings.items()},
                      "prefixMs": {name: timing["prefixMs"] for name, timing in timings.items()}})
    identical = all(case["identical"] for case in cases)
    # The worker's own verdict must be the one its digests give, and the
    # software fixture never passes with a difference. Hardware timings of a
    # run whose variants disagree are kept, marked, and must not be adopted.
    assert result["identicalOutput"] is identical and (identical or not software)
    return {"identicalOutput": identical, "cases": cases}
