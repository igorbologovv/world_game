#!/usr/bin/env python3
"""Temporal flicker audit for time-frozen coastal capture sequences.

Input: flicker-<label>-NNN.png frames written by `geography_coast_flight`
with GEOGRAPHY_COAST_FLICKER=FRAMES,STEP_M. The camera moves by a few
centimetres per frame and the ocean time is frozen, so consecutive frames are
almost identical. The audit reports:

* blips: pixels that jump by more than 24/255 for one or two frames and
  then return to within 8/255 of the value before the jump, split into the
  shoreline band (within 12 px of a water/land edge, water meaning blue minus
  red above -20) and elsewhere;
* the largest share of the frame changing by more than 24/255 between two
  consecutive frames (pops of streamed geometry or shelf grids).

Writes <dir>/flicker-<label>-heat.png with blip locations over the first frame.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image


def load(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)


def audit(directory: Path, label: str):
    frames = sorted(directory.glob(f"flicker-{label}-[0-9][0-9][0-9].png"))
    if len(frames) < 4:
        return None
    images = np.stack([load(path) for path in frames])
    count, height, width, _ = images.shape
    blips = np.zeros((height, width), np.int32)
    for run in (1, 2):
        for k in range(1, count - run):
            before, after = images[k - 1], images[k + run]
            returned = np.abs(after - before).max(axis=2) < 8
            jumped = np.ones((height, width), bool)
            for inner in images[k:k + run]:
                jumped &= np.abs(inner - before).max(axis=2) > 24
                jumped &= np.abs(inner - after).max(axis=2) > 24
            blips += returned & jumped
    changes = [float((np.abs(images[k + 1] - images[k]).max(axis=2) > 24).mean())
               for k in range(count - 1)]
    water = images[..., 2] - images[..., 0] > -20
    edge = np.zeros((height, width), bool)
    for frame in water[:: max(1, count // 8)]:
        e = np.zeros_like(frame)
        e[1:] |= frame[1:] != frame[:-1]
        e[:, 1:] |= frame[:, 1:] != frame[:, :-1]
        edge |= e
    band = edge.copy()
    for _ in range(12):
        grown = band.copy()
        grown[1:] |= band[:-1]
        grown[:-1] |= band[1:]
        grown[:, 1:] |= band[:, :-1]
        grown[:, :-1] |= band[:, 1:]
        band = grown
    heat = (images[0] // 2).astype(np.uint8)
    heat[edge] = [0, 90, 160]
    heat[blips > 0] = [255, 40, 40]
    Image.fromarray(heat).save(directory / f"flicker-{label}-heat.png")
    return {
        "frames": count,
        "shore_blip_pixels": int(((blips > 0) & band).sum()),
        "other_blip_pixels": int(((blips > 0) & ~band).sum()),
        "blip_events": int(blips.sum()),
        "band_pixels": int(band.sum()),
        "max_changed_share": max(changes),
        "median_changed_share": float(np.median(changes)),
    }


def main():
    directory = Path(sys.argv[1])
    labels = sys.argv[2:] or ["14", "85", "700", "1500"]
    print("label,frames,shore_blip_pixels,other_blip_pixels,blip_events,shore_band_pixels,"
          "max_changed_share,median_changed_share")
    for label in labels:
        result = audit(directory, label)
        if result:
            print(f"{label},{result['frames']},{result['shore_blip_pixels']},"
                  f"{result['other_blip_pixels']},{result['blip_events']},{result['band_pixels']},"
                  f"{result['max_changed_share']:.5f},{result['median_changed_share']:.5f}")


if __name__ == "__main__":
    main()
