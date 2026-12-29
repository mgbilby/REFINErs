#!/usr/bin/env python3
"""Generate deterministic 10k multi-format fixtures from customers_10k.csv.

Outputs alongside the input CSV:
  - customers_10k.tsv
  - customers_10k.json
  - customers_10k.xml
  - customers_10k.xlsx
  - customers_10k.ods

Pure Python stdlib (csv, json, zipfile, xml.sax.saxutils).
"""

import argparse
import csv
import json
import os
import zipfile
from xml.sax.saxutils import escape


def col_letter(idx: int) -> str:
    res = []
    n = idx + 1
    while n > 0:
        n, rem = divmod(n - 1, 26)
        res.append(chr(ord("A") + rem))
    return "".join(reversed(res))


def write_tsv(headers, rows, out_path):
    with open(out_path, "w", encoding="utf-8", newline="") as f:
        writer = csv.writer(f, delimiter="\t", lineterminator="\n")
        writer.writerow(headers)
        writer.writerows(rows)


def write_json(headers, rows, out_path):
    records = [{h: row[i] for i, h in enumerate(headers)} for row in rows]
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(records, f, separators=(",", ":"))


def write_xml(headers, rows, out_path):
    with open(out_path, "w", encoding="utf-8") as f:
        f.write('<?xml version="1.0" encoding="UTF-8"?>\n<rows>\n')
        for row in rows:
            f.write("  <row>")
            for h, val in zip(headers, row):
                if val == "":
                    f.write(f"<{h}/>")
                else:
                    f.write(f"<{h}>{escape(val)}</{h}>")
            f.write("</row>\n")
        f.write("</rows>\n")


def write_xlsx(headers, rows, out_path):
    sheet_parts = [
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>',
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>',
    ]
    all_rows = [headers] + rows
    for r_idx, row in enumerate(all_rows, start=1):
        cells = []
        for c_idx, val in enumerate(row):
            if val == "":
                continue
            ref = f"{col_letter(c_idx)}{r_idx}"
            if r_idx > 1 and c_idx in (0, 4):
                try:
                    float(val)
                    cells.append(f'<c r="{ref}"><v>{val}</v></c>')
                    continue
                except ValueError:
                    pass
            cells.append(f'<c r="{ref}" t="inlineStr"><is><t xml:space="preserve">{escape(val)}</t></is></c>')
        sheet_parts.append(f'<row r="{r_idx}">{"".join(cells)}</row>')
    sheet_parts.append("</sheetData></worksheet>")
    sheet_xml = "".join(sheet_parts)

    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        "</Types>"
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>'
        "</Relationships>"
    )
    workbook = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        '<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>'
    )
    wb_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>'
        "</Relationships>"
    )

    with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", rels)
        zf.writestr("xl/workbook.xml", workbook)
        zf.writestr("xl/_rels/workbook.xml.rels", wb_rels)
        zf.writestr("xl/worksheets/sheet1.xml", sheet_xml)


def write_ods(headers, rows, out_path):
    parts = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<office:document-content '
        'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
        'xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" '
        'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" '
        'office:version="1.2">',
        '<office:body><office:spreadsheet><table:table table:name="Sheet1">',
    ]
    for r_idx, row in enumerate([headers] + rows):
        cells = []
        for c_idx, val in enumerate(row):
            if val == "":
                cells.append("<table:table-cell/>")
                continue
            num_cell = None
            if r_idx > 0 and c_idx in (0, 4):
                try:
                    float(val)
                    num_cell = f'<table:table-cell office:value-type="float" office:value="{val}"><text:p>{val}</text:p></table:table-cell>'
                except ValueError:
                    num_cell = None
            if num_cell is not None:
                cells.append(num_cell)
            else:
                cells.append(f'<table:table-cell office:value-type="string"><text:p>{escape(val)}</text:p></table:table-cell>')
        parts.append(f'<table:table-row>{"".join(cells)}</table:table-row>')
    parts.append("</table:table></office:spreadsheet></office:body></office:document-content>")
    content_xml = "".join(parts)

    manifest_xml = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">'
        '<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>'
        '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>'
        "</manifest:manifest>"
    )

    with zipfile.ZipFile(out_path, "w") as zf:
        zf.writestr("mimetype", "application/vnd.oasis.opendocument.spreadsheet", compress_type=zipfile.ZIP_STORED)
        zf.writestr("META-INF/manifest.xml", manifest_xml, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("content.xml", content_xml, compress_type=zipfile.ZIP_DEFLATED)


def main():
    parser = argparse.ArgumentParser(description="Generate multi-format 10k fixtures from CSV")
    parser.add_argument("--csv", default="scripts/data/customers_10k.csv", help="Input CSV path")
    parser.add_argument("--out-dir", default="", help="Output directory (default: same as --csv)")
    args = parser.parse_args()

    out_dir = args.out_dir or os.path.dirname(os.path.abspath(args.csv))
    os.makedirs(out_dir, exist_ok=True)
    stem = os.path.splitext(os.path.basename(args.csv))[0]

    with open(args.csv, "r", encoding="utf-8", newline="") as f:
        reader = csv.reader(f)
        headers = next(reader)
        rows = list(reader)

    targets = [
        ("tsv", write_tsv),
        ("json", write_json),
        ("xml", write_xml),
        ("xlsx", write_xlsx),
        ("ods", write_ods),
    ]
    for ext, fn in targets:
        out_path = os.path.join(out_dir, f"{stem}.{ext}")
        fn(headers, rows, out_path)
        print(f"wrote {out_path} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
