"""Measure on-device OCR on synthetic scans. Requires the Windows Simplified Chinese fonts and OCR."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import date, timedelta
from functools import lru_cache
from io import BytesIO
import json
import os
from pathlib import Path
from random import Random
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image, ImageDraw, ImageFont
from reportlab.graphics.barcode.qrencoder import QRCode, QRErrorCorrectLevel
from reportlab.lib.utils import ImageReader
from reportlab.pdfgen.canvas import Canvas


@lru_cache(maxsize=128)
def font(family, size):
    if family == "noto":
        path = Path(__file__).resolve().parents[1] / "assets/NotoSansSC.ttf"
        face = ImageFont.truetype(str(path), size)
        face.set_variation_by_name("Regular")
        return face
    return ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts" / family), size)


def in_words(cents):
    """Independent fixture writer for values below 10,000 yuan."""
    digits = "零壹贰叁肆伍陆柒捌玖"
    whole, fraction = divmod(abs(cents), 100)
    text = ""
    for unit, place in [("仟", 1000), ("佰", 100), ("拾", 10), ("", 1)]:
        n = whole // place % 10
        if n:
            text += digits[n] + unit
        elif text and whole % place and not text.endswith("零"):
            text += "零"
    text = (text or "零") + "元"
    if fraction // 10:
        text += digits[fraction // 10] + "角"
    elif fraction:
        text += "零"
    if fraction % 10:
        text += digits[fraction % 10] + "分"
    elif not fraction:
        text += "整"
    return ("负" if cents < 0 else "") + text


def add_code(image, number, net, issued):
    prefix = "01,32,," if len(number) == 20 else "01,10,012345678901,"
    qr = QRCode(None, QRErrorCorrectLevel.M)
    qr.addData(f"{prefix}{number},{net / 100:.2f},{issued:%Y%m%d},,8C9D")
    qr.make()
    n = qr.getModuleCount()
    code = Image.new("RGB", (n + 8, n + 8), "white")
    for y in range(n):
        for x in range(n):
            if qr.isDark(y, x):
                code.putpixel((4 + x, 4 + y), (0, 0, 0))
    image.paste(code.resize((246, 246), Image.Resampling.NEAREST), (68, 68))


def make_scan(path, i, rng):
    family = ["noto", "msyh.ttc", "simsun.ttc", "simhei.ttf", "Deng.ttf"][i % 5]
    h = rng.randrange(32, 48)
    if i % 4 == 0:
        number = f"{rng.randrange(10**8):08}"
    else:
        number = f"2633{rng.randrange(1, 6)}{rng.randrange(10**15):015}"
    issued = date(2026, 1, 1) + timedelta(days=rng.randrange(365))
    cents = rng.choice([rng.randint(1, 999990), rng.randint(1, 50000), rng.randint(1, 9000)])
    if i % 7 == 0:
        cents = -cents
    whole, fraction = divmod(abs(cents), 100)
    price = (f"{whole:,}" if i % 2 else str(whole)) + f".{fraction:02}"
    amount = (("￥-" if i % 2 else "-￥") if cents < 0 else "￥") + price
    seller = "合成测试电子有限公司"
    image = Image.new("RGB", (2400, 1600), "white")
    draw = ImageDraw.Draw(image)
    ink = ["#911c12", "black", "#6f0a02"][i % 3]

    def put(x, y, text, color="black", size=h):
        draw.text((x, y), text, font=font(family, size), fill=color)

    put(740, 70, "电子发票（普通发票）", ink, 75)
    put(1480, 190, "发票号码：", ink)
    put(1486 + 5*h, 190 + rng.randint(-3, 3), number)
    put(1480, 265, "开票日期：", ink)
    put(1486 + 5*h, 265 + rng.randint(-2, 3), issued.strftime("%Y年%m月%d日"))
    draw.rectangle((70, 375, 2330, 1450), outline=ink, width=2)
    for y in [600, 1110, 1230, 1360]:
        draw.line((70, y, 2330, y), fill=ink, width=2)
    put(110, 422, "购买方名称：合成买方研究中心")
    put(1190, 422, "销售方名称：" + seller)
    put(110, 510, "纳税人识别号：913301012345678901", ink, h-4)
    put(1190, 510, "纳税人识别号：913302012345678902", ink, h-4)
    for x, label in [(190, "项目名称"), (790, "数量"), (1150, "单价"), (1550, "金额"), (2050, "税额")]:
        put(x, 648, label, ink)
    put(128, 762, "*电子元件* 实验材料")
    put(806, 762, "1")
    net = round(cents / 1.13)
    for x, value in [(1120, net), (1520, net), (2020, cents - net)]:
        put(x, 762, f"{value / 100:.2f}")
    put(150, 1137, "合  计", ink)
    put(1500, 1137, f"￥{net / 100:.2f}")
    put(2020, 1137, f"￥{(cents - net) / 100:.2f}")
    if i % 3:
        put(115, 1260, "价税合计（大写）", ink)
        put(121 + 8*h, 1260, in_words(cents))
        put(1600, 1260, "（小写）", ink)
    else:
        put(1300, 1260, "价税合计（小写）", ink)
    put(1606 + 4*h, 1260 + rng.randint(-2, 2), amount)
    put(120, 1386, "备注：合成样本，订单号 0000000123456789", ink, h-6)
    if i % 3 == 1:
        add_code(image, number, net, issued)
    rotation = [0, 0, 0, 0, 90, 180, 270, 0][i % 8]
    if rotation:
        image = image.rotate(rotation, expand=True)
    if i % 4 in (1, 2):
        image = image.resize((image.width*2//3, image.height*2//3), Image.Resampling.LANCZOS)
        buffer = BytesIO()
        image.save(buffer, format="JPEG", quality=78)
        buffer.seek(0)
        bitmap = ImageReader(buffer)
    else:
        bitmap = ImageReader(image)
    pdf = Canvas(str(path), pagesize=(image.width/3, image.height/3), invariant=True)
    pdf.drawImage(bitmap, 0, 0, image.width/3, image.height/3)
    pdf.showPage()
    pdf.save()
    return dict(number=number, amount=cents, date=issued.isoformat(), seller=seller)


def measure(exe, root, count, seed):
    rng = Random(seed)
    paths = [root / f"scan-{i:04}.pdf" for i in range(count)]
    expected = [make_scan(path, i, rng) for i, path in enumerate(paths)]

    def inspect(path):
        call = subprocess.run([exe, "inspect", "--invoice", path], cwd=root, capture_output=True,
                              encoding="utf-8", timeout=60, env=dict(os.environ, PAYMERGE_DATA_DIR=str(root / "cache")))
        if call.returncode:
            raise RuntimeError(call.stderr)
        row = json.loads(call.stdout)
        if row.get("ocr") == "unavailable":
            raise RuntimeError("Windows Simplified Chinese OCR is unavailable.")
        assert not row["has_text"] and row["requires_confirmation"], path
        return row

    fields = {name: Counter() for name in expected[0]}
    both = codes = 0
    review = []
    with ThreadPoolExecutor(max_workers=3) as pool:
        for i, (want, row) in enumerate(zip(expected, pool.map(inspect, paths))):
            for key, value in want.items():
                state = row[key]["status"]
                if state == "recognized" and row[key]["values"] != value:
                    state = "incorrect"
                fields[key][state] += 1
            if all(row[key].get("values") == want[key] for key in ("number", "amount")):
                both += 1
            else:
                review.append(i)
            codes += row["invoice_qr"]
    return dict(seed=seed, count=count, fields=fields, both_correct=both, invoice_qr=codes,
                review_required=count, incomplete_or_incorrect=review)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--count", type=int, default=180)
    parser.add_argument("--seed", type=int, default=270102)
    args = parser.parse_args()
    if os.name != "nt" or args.count < 1:
        parser.error("Use Windows with a positive sample count.")
    with TemporaryDirectory(prefix="paymerge-scans-") as directory:
        result = measure(args.exe.resolve(strict=True), Path(directory), args.count, args.seed)
    print(json.dumps(result, indent=2))
