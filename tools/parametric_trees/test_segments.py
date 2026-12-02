"""Regression checks for the geometry and binary contracts used by the experiment."""

import json
import tempfile
import unittest
from pathlib import Path

import numpy as np

from adtree import spanning_forest
from segments import (
    ROOT, SEGMENT, UV_RECORD, Segment, fit_uv, junctions, load_result, ring_frames,
    rounded, tube_surfaces, write_records,
)


def segment(start, end, r0, r1, parent=ROOT):
    return Segment(np.array(start, dtype=float), np.array(end, dtype=float), r0, r1, parent, 3)


class SegmentTests(unittest.TestCase):
    def test_bent_continuation_shares_every_ring_position_and_uv(self):
        segments = [
            segment((0, 0, 0), (0, 1, 0), .4, .3),
            segment((0, 1, 0), (1, 1, 0), .3, .15, 0),
        ]
        frames, connections, lengths = ring_frames(segments)
        self.assertEqual(connections, {0: 1})
        uv = fit_uv(segments, frames, connections, lengths, {})
        (_, first, first_faces, first_uv), (_, second, second_faces, second_uv) = (
            tube_surfaces(segments, uv, 12)
        )
        np.testing.assert_array_equal(first[13:26], second[:13])
        np.testing.assert_array_equal(first_uv[13:26], second_uv[:13])
        self.assertEqual(len(first_faces), 36)  # Side and root cap.
        self.assertEqual(len(second_faces), 36)  # Side and tip cap.

    def test_differing_radii_at_a_terminal_fork_get_an_overlap(self):
        segments = [
            segment((0, 0, 0), (0, 1, 0), .4, .2),
            segment((0, 1, 0), (1, 1, 0), .09, .04, 0),
        ]
        frames, connections, lengths = ring_frames(segments)
        self.assertFalse(connections)
        [(child, center, radius)] = junctions(segments, connections, lengths)
        self.assertEqual(child, 1)
        np.testing.assert_array_equal(center, segments[0].end)
        self.assertEqual(radius, .09)
        uv = fit_uv(segments, frames, connections, lengths, {})
        self.assertEqual(len(list(tube_surfaces(segments, uv, 12))), 3)

    def test_interior_fork_uses_projected_axial_uv_and_no_ball(self):
        segments = [
            segment((0, 0, 0), (0, 3, 0), .4, .2),
            segment((0, 1.5, 0), (1, 1.5, 0), .15, .12, 0),
        ]
        frames, connections, lengths = ring_frames(segments)
        uv = fit_uv(segments, frames, connections, lengths, {})
        self.assertFalse(junctions(segments, connections, lengths))
        self.assertEqual(uv[1][2], .5)

    def test_reverse_child_gets_overlap_at_exposed_parent_start(self):
        segments = [
            segment((0, 0, 0), (0, 1, 0), .4, .2),
            segment((0, 0, 0), (0, -1, 0), .09, .04, 0),
        ]
        _, connections, lengths = ring_frames(segments)
        [(child, center, radius)] = junctions(segments, connections, lengths)
        self.assertEqual(child, 1)
        np.testing.assert_array_equal(center, segments[0].start)
        self.assertEqual(radius, .09)

    def test_binary_matches_json_including_unsigned_root_sentinel(self):
        segments = rounded([segment((0, 0, 0), (0, 1.1, 0), .4, .2)])
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            write_records(output / "tree.bin", b"PTRE", SEGMENT, [segments[0].record()])
            write_records(output / "tree.uv.bin", b"PTUV", UV_RECORD, [(0, 0, 0, 1, -3)])
            (output / "tree.json").write_text(json.dumps({"segments": [segments[0].json()]}))
            self.assertEqual((output / "tree.bin").stat().st_size, 12 + 40)
            _, decoded, uv = load_result(output)
            self.assertEqual(decoded[0].record(), segments[0].record())
            self.assertEqual(decoded[0].parent_id, 0xFFFFFFFF)
            self.assertEqual(uv, [(0, 0, 0, 1, -3)])

    def test_adtree_weld_repair_drops_duplicate_and_cycle_edges(self):
        points = np.array([(0, 0, 0), (1, 0, 0), (2, 0, 0), (4, 0, 0)], dtype=float)
        edges = np.array([(0, 1), (0, 2), (1, 0), (1, 2)])
        radii = np.array([(1, 1), (1, 1), (.5, .5), (1, 1)])
        keep, labels = spanning_forest(points, edges, radii)
        np.testing.assert_array_equal(keep, [True, False, False, True])
        self.assertEqual(labels[0], labels[2])
        self.assertNotEqual(labels[0], labels[3])


if __name__ == "__main__":
    unittest.main()
