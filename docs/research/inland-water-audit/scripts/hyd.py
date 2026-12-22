"""Read island-ch6 run fields and the GLHYDRO1 snapshot (read-only diagnostics)."""
import json, struct, math, os
import numpy as np

RUN = os.environ.get("AUDIT_RUN", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../../vendor/igor-renderer/island-ch6/k40-dt10000"))
R = 3_389_501.1
NONE = 0xFFFFFFFF


def summary():
    return json.load(open(os.path.join(RUN, "summary.json")))


S = summary()
COLS, ROWS, LR, X0, Y0 = S["columns"], S["rows"], S["lattice_rows"], S["x0"], S["y0"]
N = COLS * ROWS
SPACING = math.pi * R / LR


def f32(name):
    return np.fromfile(os.path.join(RUN, name), dtype="<f4").reshape(ROWS, COLS)


def u32(name):
    return np.fromfile(os.path.join(RUN, name), dtype="<u4").reshape(ROWS, COLS)


def u8(name):
    return np.fromfile(os.path.join(RUN, name), dtype="u1").reshape(ROWS, COLS)


def row_area():
    y = np.arange(ROWS) + Y0
    north = math.pi * (0.5 - y / LR)
    south = math.pi * (0.5 - (y + 1) / LR)
    return R ** 2 * 2 * math.pi / (2 * LR) * (np.sin(north) - np.sin(south))


AREA = np.repeat(row_area()[:, None], COLS, axis=1)


def lonlat(cell):
    y, x = divmod(int(cell), COLS)
    lat = 90.0 - (y + Y0 + 0.5) / LR * 180.0
    lon = (x + X0 + 0.5) / (2 * LR) * 360.0 - 180.0
    return lat, lon


def read_snapshot(path=os.path.join(RUN, "hydrology-recovered.bin")):
    b = open(path, "rb").read()
    body = b[:-8]
    at = 0
    magic = body[0:8]
    fmt, model = struct.unpack_from("<II", body, 8)
    fp, = struct.unpack_from("<Q", body, 16)
    cells, count = struct.unpack_from("<II", body, 24)
    at = 32
    sec = {}
    for _ in range(count):
        tag = body[at:at + 4].decode(); kind = body[at + 4]
        ln, = struct.unpack_from("<Q", body, at + 5)
        at += 13
        sec[tag] = body[at:at + ln]
        at += ln
    assert at == len(body), (at, len(body))
    h = {"magic": magic, "model": model, "cells": cells}
    h["height"] = np.frombuffer(sec["HGHT"], "<f4").reshape(ROWS, COLS)
    h["marine"] = np.frombuffer(sec["MARN"], "u1").reshape(ROWS, COLS) != 0
    w = np.frombuffer(sec["WATR"], "<f4").reshape(N, 3)
    h["runoff"] = w[:, 0].reshape(ROWS, COLS); h["precip"] = w[:, 1].reshape(ROWS, COLS); h["lake_evap"] = w[:, 2].reshape(ROWS, COLS)
    h["receiver"] = np.frombuffer(sec["RECV"], "<u4").reshape(ROWS, COLS)
    h["lake"] = np.frombuffer(sec["LAKE"], "<u4").reshape(ROWS, COLS)
    h["discharge"] = np.frombuffer(sec["DISC"], "<f8").reshape(ROWS, COLS)
    h["area"] = np.frombuffer(sec["AREA"], "<f4").reshape(ROWS, COLS)
    h["regime"] = np.frombuffer(sec["REGM"], "u1").reshape(ROWS, COLS, 12)
    h["catchment"] = np.frombuffer(sec["CTCH"], "<u4").reshape(ROWS, COLS)
    h["leaf"] = np.frombuffer(sec["LEAF"], "<u4").reshape(ROWS, COLS)
    dt = np.dtype([("floor", "<u4"), ("birth", "<f4"), ("spill", "<f4"), ("parent", "<u4"), ("ws_area", "<f8"), ("e0", "<u4"), ("e1", "<u4")])
    h["depr"] = np.frombuffer(sec["DEPR"], dt)
    lt = np.dtype([("depression", "<u4"), ("floor", "<u4"), ("state", "u1"), ("floor_m", "<f8"), ("spill_m", "<f8"), ("e0", "<u4"), ("e1", "<u4"),
                   ("stage", "<f8"), ("area", "<f8"), ("volume", "<f8"), ("inflow", "<f8"), ("precip", "<f8"), ("evap", "<f8"), ("replaced", "<f8"),
                   ("outflow", "<f8"), ("catch_area", "<f8"), ("down", "<u4"), ("catchment", "<u4")])
    h["lakes"] = np.frombuffer(sec["LAKS"], lt)
    h["loff"] = np.frombuffer(sec["LOFF"], "<u4")
    h["lcel"] = np.frombuffer(sec["LCEL"], "<u4")
    h["lwet"] = np.frombuffer(sec["LWET"], "<f8")
    bal = np.frombuffer(sec["BALN"], "<f8")
    names = ["precipitation", "snowfall", "snowmelt", "evapotranspiration", "infiltration", "recharge", "runoff", "glacier", "bucket_residual",
             "replaced_runoff", "lake_precipitation", "lake_evaporation", "ocean", "terminal_residual", "lake_area", "lake_volume", "sublimation",
             "glacier_transferred", "glacier_calving"]
    h["balance"] = dict(zip(names, bal))
    h["tail_checksum"] = b[-8:]
    return h
