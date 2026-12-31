"""Exercise the Windows CLI through the same subprocess pipes an agent uses."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from PIL import Image
import pypdfium2
from reportlab.graphics.barcode.qrencoder import QRCode, QRErrorCorrectLevel
from reportlab.pdfgen import canvas
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.lib.utils import ImageReader


def check_scan(call, root, invoice):
    with closing(pypdfium2.PdfDocument(root / invoice)) as original:
        pixels = original[0].render(scale=3).to_pil().convert("RGB")
    scan = "扫描件.pdf"
    pdf = canvas.Canvas(str(root / scan), pagesize=(pixels.width, pixels.height))
    pdf.drawImage(ImageReader(pixels), 0, 0)
    pdf.showPage()
    pdf.save()

    inspect = ["inspect", "--invoice", scan]
    offline = call(inspect + ["--no-ocr"])
    assert not offline["has_text"] and offline["ocr"] == "skipped" and offline["requires_confirmation"]
    assert offline["number"]["status"] == offline["amount"]["status"] == "missing"
    read = call(inspect)
    assert read["ocr"] in ("used", "unavailable"), read
    assert not read["has_text"] and read["requires_confirmation"]
    # Language availability and glyph results vary by Windows installation.
    # Supplying both fields still cannot bypass the human review of a scan.
    args = ["merge", "--invoice", scan, "--purchase", "购买 图.png", "--payment", "支付 图.jpg",
            "--output", "扫描合并.pdf", "--number", "00001234", "--amount", "12.30"]
    assert call(args, 1)["error"]["code"] == "review_required"
    assert not (root / "扫描合并.pdf").exists()
    assert call(args + ["--confirm"])["page_count"] == 1

    # A stale text layer or a plain-text first page cannot waive scan review.
    for same_page in (False, True):
        pdf = canvas.Canvas(str(root / scan), pagesize=(pixels.width, pixels.height))
        text = pdf.beginText(50, 980)
        text.setFont("invoice", 18)
        if same_page:
            text.setTextRenderMode(3)
        text.textLine("发票号码：00009999")
        text.textLine("小写：98.76")
        pdf.drawText(text)
        if not same_page:
            pdf.showPage()
        pdf.drawImage(ImageReader(pixels), 0, 0)
        pdf.showPage()
        pdf.save()
        for flags in [[], ["--no-ocr"]]:
            checked = call(inspect + flags)
            assert checked["requires_confirmation"] and checked["ocr"]
            verify = ["merge", "--invoice", scan, "--purchase", "购买 图.png", "--payment", "支付 图.jpg", "--output", "未核对.pdf"]
            assert call(verify + flags, 1)["error"]["code"] == "review_required"
            assert not (root / "未核对.pdf").exists()

    # Invoice QR codes may encode a net amount. Never infer the gross amount
    # from a code alone. Use only the identifiers, even without an OCR pack.
    qr = QRCode(None, QRErrorCorrectLevel.M)
    qr.addData("01,10,012345678901,00001234,82.20,20240229,00001234567890123456,AC4D,")
    qr.make()
    n = qr.getModuleCount()
    image = Image.new("L", (n + 8, n + 8), 255)
    for y in range(n):
        for x in range(n):
            if qr.isDark(y, x):
                image.putpixel((x + 4, y + 4), 0)
    pdf = canvas.Canvas(str(root / scan), pagesize=(600, 400))
    pdf.drawImage(ImageReader(image.resize((450, 450), Image.Resampling.NEAREST)), 20, 260, 120, 120)
    pdf.showPage()
    pdf.save()
    identified = call(inspect)
    assert identified["invoice_qr"] and identified["requires_confirmation"], identified
    assert identified["number"] == {"status": "recognized", "values": "00001234"}
    assert identified["date"]["values"] == "2024-02-29"
    assert identified["amount"]["status"] == "missing"


def check_merge_layout(call, root):
    # A 538:456 page fits a 1889-pixel RGB row, with PDFium stride padding.
    pdf = canvas.Canvas(str(root / "方向.pdf"))
    colors = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)]
    for w, h in [(538, 456), (456, 538), (538, 456)]:
        pdf.setPageSize((w, h))
        for i, color in enumerate(colors):
            pdf.setFillColorRGB(*(v / 255 for v in color))
            pdf.rect((i % 2) * w / 2, (1 - i // 2) * h / 2, w / 2, h / 2, fill=1, stroke=0)
        pdf.showPage()
    pdf.save()
    Image.new("RGBA", (32, 32), (255, 0, 0, 128)).save(root / "透明.png")
    photo = Image.new("RGB", (64, 32), "blue")
    photo.paste("lime", (0, 0, 32, 32))
    exif = photo.getexif()
    exif[274] = 6  # Clockwise quarter turn, left/right becomes top/bottom.
    photo.save(root / "旋转.jpg", exif=exif)
    output = root / "方向合并.pdf"
    args = ["merge", "--invoice", "方向.pdf", "--purchase", "透明.png", "--payment", "旋转.jpg",
            "--number", "00001234", "--amount", "12.30", "--confirm", "--output", output.name]
    assert call(args)["page_count"] == 2
    with closing(pypdfium2.PdfDocument(output)) as document:
        assert len(document) == 2
        for index, order in enumerate([[0, 1, 2, 3, 1, 3, 0, 2], [0, 1, 2, 3]]):
            page = document[index]
            assert abs(page.get_width() - 210 * 72 / 25.4) < 0.01
            assert abs(page.get_height() - 297 * 72 / 25.4) < 0.01
            image = page.render().to_pil().convert("RGB")
            for i, expected in enumerate(order):
                pixel = image.getpixel(((1 + i % 2) * image.width // 3, (1 + 2 * (i // 2)) * image.height // 8))
                assert pixel == colors[expected], (index, i, pixel)
        assert image.getpixel((image.width // 4, image.height * 3 // 4)) == (255, 127, 127)
        assert image.getpixel((image.width * 3 // 4, image.height * 5 // 8))[1] > 240
        assert image.getpixel((image.width * 3 // 4, image.height * 7 // 8))[2] > 240

    # Reject a corrupt IEND checksum or absent JPEG end marker even after all pixels.
    png = (root / "透明.png").read_bytes()
    jpeg = (root / "旋转.jpg").read_bytes()
    output.write_bytes(b"original")
    before = set(root.iterdir())
    for name, corrupt in [("透明.png", png[:-1] + b"\x00"), ("旋转.jpg", jpeg[:-2])]:
        (root / name).write_bytes(corrupt)
        assert call(args + ["--overwrite"], 1)["error"]["code"] == "merge_failed"
        assert output.read_bytes() == b"original" and set(root.iterdir()) == before
        (root / name).write_bytes(png if name.endswith(".png") else jpeg)


def check_cli(exe, root):
    def call(args, expected=0):
        result = subprocess.run(
            [exe, *args], cwd=root, env={**os.environ, "PAYMERGE_DATA_DIR": str(root / "cache")},
            capture_output=True, encoding="utf-8", timeout=60,
        )
        assert result.returncode == expected, (result.returncode, result.stdout, result.stderr)
        assert not (result.stdout if expected else result.stderr)
        return json.loads(result.stderr if expected else result.stdout)

    invoice = "测试 发票.pdf"
    pdf = canvas.Canvas(str(root / invoice))
    font = Path(__file__).resolve().parents[1] / "assets" / "NotoSansSC.ttf"
    pdfmetrics.registerFont(TTFont("invoice", str(font)))
    pdf.setFont("invoice", 14)
    pdf.drawString(30, 700, "发票号码：00001234")
    pdf.drawString(30, 650, "小写：12.30")
    pdf.showPage()
    pdf.drawString(30, 700, "Invoice page 2")
    pdf.showPage()
    pdf.save()
    Image.new("RGB", (24, 24), "red").save(root / "购买 图.png")
    Image.new("RGB", (24, 24), "blue").save(root / "支付 图.jpg")
    merge = ["merge", "--invoice", invoice, "--purchase", "购买 图.png", "--payment", "支付 图.jpg"]

    # Several agents may encounter the same empty DLL cache simultaneously.
    with ThreadPoolExecutor(max_workers=6) as pool:
        reads = list(pool.map(call, [["inspect", "--invoice", invoice]] * 6))
    data = reads[0]
    assert all(other == data for other in reads)
    assert len(list((root / "cache" / "runtime").glob("*/pdfium.dll"))) == 1
    assert data["number"] == {"status": "recognized", "values": "00001234"}
    assert data["amount"] == {"status": "recognized", "values": 1230}
    assert data["has_text"] and data["page_count"] == 2
    assert "ocr" not in data and not data["requires_confirmation"]
    records = ["inspect", "--invoice", invoice, "--purchase", "购买 图.png", "--purchase", "购买 图.png"]
    assert call(records + ["--no-ocr"], 2)["error"]["code"] == "invalid_arguments"
    checked = call(records + ["--payment", "购买 图.png"])
    assert checked["amount"] == data["amount"] and "records" in checked
    if checked["records"] is not None:
        group = checked["records"]["purchases"]
        assert group["duplicate"] and group["total"] is None and len(group["amounts"]) == 2
        payment = checked["records"]["payments"]
        assert payment["duplicate"] and payment["total"] is None
    check_scan(call, root, invoice)
    assert call(merge, 2)["error"]["code"] == "invalid_arguments"
    assert call(merge + ["--output", "--overwrite"], 2)["error"]["code"] == "invalid_arguments"
    assert not (root / "--overwrite").exists()
    empty_dir = ["--output-dir", "", "--name", "测试", "--student-id", "0001"]
    assert call(merge + empty_dir, 2)["error"]["code"] == "invalid_arguments"
    keep = root / "keep.txt"
    keep.write_bytes(b"preserve")
    (root / "folder.pdf").mkdir()
    for target in ["keep.txt", "folder.pdf", "missing/file.pdf"]:
        assert call(merge + ["--output", target, "--overwrite"], 1)["error"]["code"] == "invalid_output"
    assert keep.read_bytes() == b"preserve"
    named = ["--output-dir", ".", "--name", "张三", "--student-id", "00260001"]
    merged = call(merge + named)
    output = root / "张三_00260001_12.30_1234.pdf"
    assert Path(merged["output"]) == output and merged["page_count"] == 2
    with closing(pypdfium2.PdfDocument(output)) as document:
        assert len(document) == 2
        page = document[len(document) - 1]
        image = page.render().to_pil().convert("RGB")
        left = image.getpixel((image.width // 4, image.height * 3 // 4))
        right = image.getpixel((image.width * 3 // 4, image.height * 3 // 4))
        assert left[0] > 240 and left[2] < 15 and right[2] > 240 and right[0] < 15

    Image.new("RGB", (24, 24), "lime").save(root / "购买2.png")
    Image.new("RGB", (24, 24), "yellow").save(root / "支付2.png")
    multi = call(merge + ["--purchase", "购买2.png", "--payment", "支付2.png", "--output", "多单.pdf"])
    with closing(pypdfium2.PdfDocument(multi["output"])) as document:
        assert len(document) == multi["page_count"] == 2
        result = document[1].render().to_pil().convert("RGB")
        # At screen resolution the center scanline blends both halves.
        upper = (0, 0, result.width, result.height // 2 - 1)
        assert result.crop(upper).tobytes() == image.crop(upper).tobytes()
        for x, y, expected in [(1, 5, (255, 0, 0)), (2, 5, (0, 255, 0)),
                               (1, 7, (0, 0, 255)), (2, 7, (255, 255, 0))]:
            pixel = result.getpixel((result.width * x // 3, result.height * y // 8))
            assert max(abs(a - b) for a, b in zip(pixel, expected)) < 15, (pixel, expected)
    for flag in ["--purchase", "--payment"]:
        error = call(["merge", "--invoice", invoice, flag, "购买 图.png", "--output", "缺少记录.pdf"], 2)
        assert error["error"]["code"] == "invalid_arguments"

    legacy = call(merge + ["--output-dir", ".", "--name", "张三", "--group", "A组"])
    assert Path(legacy["output"]).name == "张三_A组_12.30_1234.pdf"
    assert call(merge + named + ["--group", "A组"], 2)["error"]["code"] == "invalid_arguments"

    explicit = ["--output", output.name]
    output.write_bytes(b"existing file")
    assert call(merge + explicit, 1)["error"]["code"] == "output_exists"
    assert output.read_bytes() == b"existing file"
    pdf = canvas.Canvas(str(root / invoice))
    pdf.showPage()
    pdf.save()
    manual = merge + explicit + ["--overwrite", "--number", "00001234", "--amount", "12.30"]
    assert call(manual, 1)["error"]["code"] == "review_required"
    assert output.read_bytes() == b"existing file"
    assert call(manual + ["--confirm"])["page_count"] == 1
    with closing(pypdfium2.PdfDocument(output)) as document:
        assert len(document) == 1
    check_merge_layout(call, root)


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        check_cli(Path(sys.argv[1]).resolve(strict=True), Path(directory))
    print("CLI subprocess checks passed")
