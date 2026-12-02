"""Measure silhouette coverage against the demo's shadow-free ground captures."""
import argparse
import csv
import sys
from pathlib import Path

import numpy as np
from PIL import Image


def rgb(path):
    with Image.open(path) as image:
        return np.asarray(image.convert("RGB"), dtype=np.int16)


def coverage(directory, count):
    background = rgb(directory / f"ground-{count}.png")
    masks = [
        np.max(np.abs(rgb(directory / f"{mode}-{count}.png") - background), axis=2) > 12
        for mode in ("proc4", "dna-hw", "dna-c")
    ]
    reference, hardware, compute = masks

    def iou(a, b):
        return f"{np.count_nonzero(a & b) / np.count_nonzero(a | b):.6f}"

    return [int(np.count_nonzero(mask)) for mask in masks] + [
        iou(reference, hardware), iou(reference, compute), iou(hardware, compute),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path)
    args = parser.parse_args()
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["view", "trees", "proc4_pixels", "dna_hw_pixels", "dna_compute_pixels",
                     "proc4_hw_iou", "proc4_compute_iou", "hw_compute_iou"])
    for count in (1, 100, 1000, 7000, 10000):
        writer.writerow(["overview", count, *coverage(args.captures / "overview", count)])
    writer.writerow(["close", 1, *coverage(args.captures / "close", 1)])


if __name__ == "__main__":
    main()
