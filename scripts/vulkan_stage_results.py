"""Strict parser for the tail stage timing diagnostic; attribution, never a frame rate."""
from vulkan_lease_results import number

STAGES = ("tail-index", "tail-select", "tail-analyze", "tail-qoi", "tail-scan", "tail-clear", "tail-pack")
CASES = (("unchanged", 0, True), ("small", 1, True), ("scroll", 4, True), ("noise", 6, True), ("refresh", 0, False))
DIMENSIONS = ((1280, 720), (1365, 767), (1920, 1080))


def summary(result, *, software=False, validation=False):
    assert result["schema"] == 1 and result["mode"] == "vulkan-gpu-tail-stages"
    assert result["software"] is software and result["validation"] is validation
    assert (result["warmup"], result["rounds"]) == (2, 8) and result["validationErrors"] == 0
    assert tuple(result["stages"]) == STAGES
    assert len(result["cases"]) == len(CASES) * len(DIMENSIONS)
    output = []
    for index, case in enumerate(result["cases"]):
        width, height = DIMENSIONS[index // len(CASES)]
        assert (case["width"], case["height"]) == (width, height)
        assert (case["name"], case["scenario"], case["compared"]) == CASES[index % len(CASES)]
        prefix = [number(value) for value in case["prefixMs"]]
        assert len(prefix) == len(STAGES)
        # A prefix can measure shorter than the one before it; keep the sign.
        added = [prefix[0]] + [prefix[stage] - prefix[stage - 1] for stage in range(1, len(STAGES))]
        output.append({"width": width, "height": height, "name": case["name"], "totalMs": prefix[-1],
                       "prefixMs": prefix, "addedMs": dict(zip(STAGES, added))})
    return output
