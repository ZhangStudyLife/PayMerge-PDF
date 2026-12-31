"""Reproducible Windows CLI measurements on synthetic invoices. No real files required."""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

from PIL import Image, ImageDraw
from reportlab.lib.pagesizes import A4, landscape
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen import canvas


class ProcessMemoryCounters(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
    ]


def run(exe, directory, *args, cache="data"):
    env = dict(os.environ, PAYMERGE_DATA_DIR=str(directory / cache))
    start = time.perf_counter()
    with subprocess.Popen([exe, *args], cwd=directory, env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, encoding="utf-8") as proc:
        try:
            out, err = proc.communicate(timeout=180)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            raise
        elapsed = time.perf_counter() - start
        if proc.returncode:
            raise RuntimeError(err or f"exit {proc.returncode}")
        # The kernel retains high-water marks until this process handle closes.
        counters = ProcessMemoryCounters()
        counters.cb = ctypes.sizeof(counters)
        if not ctypes.windll.psapi.GetProcessMemoryInfo(
                wintypes.HANDLE(int(proc._handle)), ctypes.byref(counters), counters.cb):
            raise ctypes.WinError()
        return json.loads(out), elapsed * 1000, counters.PeakWorkingSetSize


def fixtures(directory):
    font = Path(__file__).resolve().parents[1] / "assets" / "NotoSansSC.ttf"
    pdfmetrics.registerFont(TTFont("invoice", str(font)))
    for pages in [1, 16]:
        doc = canvas.Canvas(str(directory / f"{pages}.pdf"), pagesize=landscape(A4), invariant=True)
        for i in range(pages):
            doc.setFont("invoice", 17)
            doc.drawString(370, 534, "电子发票（普通发票）")
            doc.setFont("invoice", 11)
            doc.drawString(553, 507, "发票号码：26001123456789001234")
            doc.drawString(553, 485, "开票日期：2026年12月31日")
            doc.drawString(70, 432, "购买方名称：测试大学")
            doc.drawString(440, 432, "销售方名称：测试电子有限公司")
            doc.grid([60, 334, 482, 611, 782], list(range(105, 416, 31)))
            for line in range(10):
                doc.drawString(67, 394 - 31 * line, f"测试项目 {i + 1:02} / {line + 1:02}")
                doc.drawString(672, 394 - 31 * line, "123.45")
            doc.drawString(72, 72, "价税合计（大写）壹仟贰佰叁拾肆元伍角")
            doc.drawString(615, 72, "（小写）¥1,234.50")
            doc.showPage()
        doc.save()
    for name, mode, colour in [("buy.png", "RGBA", "firebrick"), ("pay.jpg", "RGB", "navy")]:
        image = Image.new(mode, (1080, 2400), "white")
        draw = ImageDraw.Draw(image)
        for y in range(50, 2300, 118):
            draw.rectangle((60, y, 900 - y % 171, y + 33), colour)
            draw.line((60, y + 61, 1010, y + 61), "gray", width=2)
        image.save(directory / name)


def measure(exe, repeats):
    with tempfile.TemporaryDirectory(prefix="paymerge-bench-") as folder:
        directory = Path(folder)
        fixtures(directory)
        result = {"bytes": exe.stat().st_size, "sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
                  "repeats": repeats}
        for kind, pages in [("cold_inspect", 1), ("inspect", 1), ("merge", 1), ("merge", 16)]:
            runs = []
            for index in range(repeats):
                args = ["merge" if kind == "merge" else "inspect", "--invoice", f"{pages}.pdf"]
                if kind == "merge":
                    args += ["--purchase", "buy.png", "--payment", "pay.jpg",
                             "--output", "merged.pdf", "--overwrite"]
                # Keep only the last cold-start cache for the warm inspection and merges.
                cache = f"cold-{index}" if kind == "cold_inspect" and index + 1 < repeats else "data"
                data, ms, peak = run(exe, directory, *args, cache=cache)
                if kind == "merge":
                    assert data["page_count"] == pages // 2 + 1
                else:
                    assert data["number"]["values"] == "26001123456789001234", data
                    assert data["amount"]["values"] == 123450, data
                assert peak > 0
                runs.append((ms, peak))
            metric = {"median_ms": round(statistics.median(ms for ms, _ in runs), 1),
                      "peak_working_set_bytes": max(peak for _, peak in runs)}
            if kind == "merge":
                metric["output_bytes"] = (directory / "merged.pdf").stat().st_size
            result[f"{kind}_{pages}"] = metric
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if os.name != "nt" or args.repeats < 1:
        parser.error("Run under Windows with a positive repeat count.")
    print(json.dumps(measure(args.exe.resolve(strict=True), args.repeats), indent=2))
