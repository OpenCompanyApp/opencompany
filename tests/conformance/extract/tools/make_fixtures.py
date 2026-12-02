#!/usr/bin/env python3
"""Builds the extraction conformance documents.

Standard library only; nothing here is imported by Rust. Every file under
``documents/`` is written by this script from literal content, so each fixture is
reproducible and free of third-party material:

    python3 tests/conformance/extract/tools/make_fixtures.py

The expected projections under ``expected/`` are *not* written here: they are recorded
by the Rust extractor (see the README) and committed, so they pin what the Rust code
does rather than what a second implementation would do.
"""

import hashlib
import io
import os
import struct
import sys
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
DOCUMENTS = os.path.join(HERE, "..", "documents")

W_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R_NS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MC_NS = "http://schemas.openxmlformats.org/markup-compatibility/2006"
A_NS = "http://schemas.openxmlformats.org/drawingml/2006/main"
P_NS = "http://schemas.openxmlformats.org/presentationml/2006/main"
PKG_REL_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
XML_DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def write(name, data):
    os.makedirs(DOCUMENTS, exist_ok=True)
    path = os.path.join(DOCUMENTS, name)
    with open(path, "wb") as handle:
        handle.write(data)
    print(f"{name:22} {len(data):7} bytes  sha256 {hashlib.sha256(data).hexdigest()[:16]}")


def xml(text):
    return (XML_DECL + text).encode("utf-8")


# ---------------------------------------------------------------- PDF

PAD = bytes([0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56,
             0xFF, 0xFA, 0x01, 0x08, 0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80,
             0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A])


def pad(password):
    return (password.encode("latin-1") + PAD)[:32]


def rc4(key, data):
    state = list(range(256))
    j = 0
    for i in range(256):
        j = (j + state[i] + key[i % len(key)]) & 0xFF
        state[i], state[j] = state[j], state[i]
    out = bytearray()
    i = j = 0
    for byte in data:
        i = (i + 1) & 0xFF
        j = (j + state[i]) & 0xFF
        state[i], state[j] = state[j], state[i]
        out.append(byte ^ state[(state[i] + state[j]) & 0xFF])
    return bytes(out)


def md5(data):
    return hashlib.md5(data).digest()


def encrypt_pair(file_id, user_password, owner_password, permissions=-1):
    """O and U values and the file key for RC4 40-bit security (revision 2)."""
    owner_key = md5(pad(owner_password or user_password))[:5]
    o_value = rc4(owner_key, pad(user_password))
    digest = md5(pad(user_password) + o_value + struct.pack("<i", permissions) + file_id)
    key = digest[:5]
    u_value = rc4(key, PAD)
    return o_value, u_value, key


def object_key(key, number, generation=0):
    return md5(key + struct.pack("<I", number)[:3] + struct.pack("<I", generation)[:2])[: len(key) + 5]


def pdf(objects, file_id, encrypt=None):
    if encrypt:
        owner, user, _ = encrypt
        objects = [*objects, b"<< /Filter /Standard /V 1 /R 2 /O <" + owner.hex().encode()
                   + b"> /U <" + user.hex().encode() + b"> /P -1 >>"]
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        if encrypt and isinstance(body, tuple):
            plain = body[0]
            body = b"<< /Length %d >>\nstream\n" % len(plain) + rc4(object_key(encrypt[2], number), plain) + b"\nendstream"
        out += b"%d 0 obj\n" % number + body + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for offset in offsets:
        out += b"%010d 00000 n \n" % offset
    trailer = b"<< /Size %d /Root 1 0 R /ID [<%s> <%s>] " % (len(objects) + 1, file_id.hex().encode(), file_id.hex().encode())
    if encrypt:
        trailer += b"/Encrypt %d 0 R " % len(objects)
    trailer += b">>"
    out += b"trailer\n" + trailer + b"\nstartxref\n%d\n%%%%EOF\n" % xref
    return bytes(out)


def text_page_pdf(lines, file_id=bytes(range(16)), encrypt=None):
    """One page, Helvetica 18pt, one text line per `lines` entry, 28pt apart."""
    content = b"BT\n/F1 18 Tf\n72 700 Td\n"
    for index, line in enumerate(lines):
        if index:
            content += b"0 -28 Td\n"
        content += b"(" + line.encode("cp1252") + b") Tj\n"
    content += b"ET\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        (content,) if encrypt else b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]
    return pdf(objects, file_id, encrypt)


def pdf_fixtures():
    write("hello.pdf", text_page_pdf(["Hello from OpenCompany.", "The quick brown fox jumps over the lazy dog.", "Café coïcidental naïve"]))
    # A scan: one page whose only content is a tiny grey image. No glyphs at all.
    pixels = bytes([10, 60, 110, 160, 60, 110, 160, 210, 110, 160, 210, 255, 160, 210, 255, 255])
    image = b"<< /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length %d >>\nstream\n" % len(pixels) + pixels + b"\nendstream"
    content = b"q 240 0 0 240 72 500 cm /Im0 Do Q\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>",
        image,
        b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream",
    ]
    write("scan.pdf", pdf(objects, bytes(range(16, 32))))
    # Password-protected (RC4, revision 2): the user password is "opencompany".
    write("protected.pdf", text_page_pdf(["Behind a password."], bytes(range(32, 48)), encrypt=encrypt_pair(bytes(range(32, 48)), "opencompany", "owner-secret")))
    # Owner password only: readable for everyone, which is how most "protected" files are.
    write("restricted.pdf", text_page_pdf(["Restricted, but readable."], bytes(range(48, 64)), encrypt=encrypt_pair(bytes(range(48, 64)), "", "owner-secret")))


# ---------------------------------------------------------------- OOXML and ODF containers

# A fixed entry timestamp: zip entries default to "now", which would make every run
# produce different bytes and different content hashes.
FIXED_TIME = (2026, 1, 1, 0, 0, 0)


def ooxml(parts):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        for name, body in parts:
            archive.writestr(zipfile.ZipInfo(name, date_time=FIXED_TIME), body, compress_type=zipfile.ZIP_DEFLATED)
    return buffer.getvalue()


def content_types(overrides, defaults=(("rels", "application/vnd.openxmlformats-package.relationships+xml"), ("xml", "application/xml"))):
    rows = "".join(f'<Default Extension="{ext}" ContentType="{kind}"/>' for ext, kind in defaults)
    rows += "".join(f'<Override PartName="/{part}" ContentType="{kind}"/>' for part, kind in overrides)
    return xml(f'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{rows}</Types>')


def rels(entries):
    rows = "".join(f'<Relationship Id="{rid}" Type="{R_NS}/{kind}" Target="{target}"/>' for rid, kind, target in entries)
    return xml(f'<Relationships xmlns="{PKG_REL_NS}">{rows}</Relationships>')


def docx_fixtures():
    def run(text, extra=""):
        return f'<w:r>{extra}<w:t xml:space="preserve">{text}</w:t></w:r>'
    def para(*body, style=None, num=None):
        props = ""
        if style or num:
            props = "<w:pPr>" + (f'<w:pStyle w:val="{style}"/>' if style else "")
            if num:
                props += f"<w:numPr><w:ilvl w:val=\"{num[1]}\"/><w:numId w:val=\"{num[0]}\"/></w:numPr>"
            props += "</w:pPr>"
        return f"<w:p>{props}{''.join(body)}</w:p>"
    def cell(*body):
        return f"<w:tc><w:tcPr><w:tcW w:w=\"2000\" w:type=\"dxa\"/></w:tcPr>{''.join(body)}</w:tc>"
    def row(*cells):
        return f"<w:tr>{''.join(cells)}</w:tr>"

    document = xml(f'''<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}" xmlns:mc="{MC_NS}" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body>
{para(run("Quarterly report"), style="berschrift1")}
{para(run("Revenue grew "), run("12%"), run(" year over year. See the "), f'<w:hyperlink r:id="rId10">{run("appendix")}</w:hyperlink>', run("."), '<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>', run("1"), '<w:r><w:fldChar w:fldCharType="end"/></w:r>')}
{para(run("Kept sentence. "), f'<w:del w:id="1" w:author="Editor" w:date="2026-01-01T00:00:00Z">{run("Deleted sentence.").replace("<w:t ", "<w:delText ").replace("</w:t>", "</w:delText>")}</w:del>', f'<w:ins w:id="2" w:author="Editor" w:date="2026-01-01T00:00:00Z">{run("Inserted sentence.")}</w:ins>')}
{para(run("Findings"), style="berschrift2")}
{para(run("First bullet"), num=(1, 0))}
{para(run("Nested bullet"), num=(1, 1))}
{para(run("Style-bound bullet"), style="Listenabsatz")}
{para(run("Numbered one"), num=(2, 0))}
{para(run("Numbered two"), num=(2, 0))}
{para(run("Letter a"), num=(2, 1))}
<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
{row(cell(para(run("Region"))), cell(para(run("Q1"))), cell(para(run("Notes"))))}
{row(cell(para(run("North"))), cell(para(run("10"))), cell(para(run("pipe | here"), '<w:r><w:br/></w:r>', run("second line"))))}
</w:tbl>
{para(f'<mc:AlternateContent xmlns:mc="{MC_NS}"><mc:Choice Requires="wps"><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><a:graphic xmlns:a="{A_NS}"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent>{para(run("Text box contents"))}</w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice><mc:Fallback>{para(run("Text box contents"))}</mc:Fallback></mc:AlternateContent>', run("A paragraph around the text box."))}
{para(run("Footer note reference"), '<w:r><w:footnoteReference w:id="1"/></w:r>')}
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
</w:body></w:document>''')

    styles = xml(f'''<w:styles xmlns:w="{W_NS}">
<w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="berschrift2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Listenabsatz"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>
</w:styles>''')

    numbering = xml(f'''<w:numbering xmlns:w="{W_NS}">
<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="&#8226;"/></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="&#8211;"/></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2."/></w:lvl>
</w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>''')

    footnotes = xml(f'''<w:footnotes xmlns:w="{W_NS}">
<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
<w:footnote w:id="1">{para(run("The footnote text."))}</w:footnote>
</w:footnotes>''')

    write("report.docx", ooxml([
        ("[Content_Types].xml", content_types([
            ("word/document.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"),
            ("word/styles.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"),
            ("word/numbering.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"),
            ("word/footnotes.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"),
        ])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "word/document.xml")])),
        ("word/_rels/document.xml.rels", rels([("rId1", "styles", "styles.xml"), ("rId2", "numbering", "numbering.xml"), ("rId3", "footnotes", "footnotes.xml")])),
        ("word/document.xml", document),
        ("word/styles.xml", styles),
        ("word/numbering.xml", numbering),
        ("word/footnotes.xml", footnotes),
    ]))


def pptx_fixtures():
    def shape(title_type, paragraphs, ph="title"):
        body = ""
        for level, text, bullet in paragraphs:
            list_style = '<a:buChar char="&#8226;"/>' if bullet else ""
            body += (f'<a:p><a:pPr lvl="{level}">{list_style}</a:pPr>'
                     f'<a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p>')
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="2" name="Shape"/><p:cNvSpPr/><p:nvPr><p:ph type="{ph}"/></p:nvPr></p:nvSpPr>'
                f'<p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>')
    def slide(shapes):
        return xml(f'<p:sld xmlns:a="{A_NS}" xmlns:p="{P_NS}" xmlns:r="{R_NS}" xmlns:mc="{MC_NS}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:sld>')
    picture = '<p:pic><p:nvPicPr><p:cNvPr id="9" name="Picture"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId7"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr/></p:pic>'
    table = (f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="4" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="685800" y="1828800"/><a:ext cx="5486400" cy="914400"/></p:xfrm>'
             f'<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid><a:gridCol w="2743200"/><a:gridCol w="2743200"/></a:tblGrid>'
             + "".join(f'<a:tr h="457200">{"".join(f"<a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>{cell}</a:t></a:r></a:p></a:txBody></a:tc>" for cell in cells)}</a:tr>' for cells in (("Quarter", "Revenue"), ("Q1", "1.2")))
             + "</a:tbl></a:graphicData></a:graphic></p:graphicFrame>")
    diagram = ('<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="6" name="Diagram"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="685800" y="2743200"/><a:ext cx="5486400" cy="2743200"/></p:xfrm>'
               '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:relIds xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" r:dm="rId5" r:lo="rId6"/></a:graphicData></a:graphic></p:graphicFrame>')
    numbered = (f'<p:sp><p:nvSpPr><p:cNvPr id="7" name="Steps"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>'
                '<a:p><a:pPr lvl="0"><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>First step</a:t></a:r></a:p>'
                '<a:p><a:pPr lvl="0"><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>Second step</a:t></a:r></a:p>'
                '<a:p><a:pPr lvl="0"><a:buNone/></a:pPr><a:r><a:t>Plain closing line</a:t></a:r></a:p></p:txBody></p:sp>')
    slide1 = slide(shape("title", [(0, "Roadmap", False)], "title") + shape("body", [(0, "Ship the extractor", True), (1, "Sandboxed child", True), (0, "Search the text", True)], "body") + picture)
    slide2 = slide(shape("title", [(0, "Numbers", False)]) + table)
    slide3 = slide(shape("title", [(0, "Diagram", False)]) + diagram + numbered)
    notes = xml(f'<p:notes xmlns:a="{A_NS}" xmlns:p="{P_NS}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
                + shape(None, [(0, "Diagram", False), (0, "First step", False)], "sldImg")  # thumbnail copy of the slide text
                + shape(None, [(0, "Mention the risk.", False)], "body")
                + '</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>')

    presentation = xml(f'<p:presentation xmlns:a="{A_NS}" xmlns:p="{P_NS}" xmlns:r="{R_NS}"><p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/><p:sldId id="258" r:id="rId4"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>')
    # Deliberately out of alphabetical order: the list, not the file names, decides.
    write("deck.pptx", ooxml([
        ("[Content_Types].xml", content_types([
            ("ppt/presentation.xml", "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"),
            ("ppt/slides/slide1.xml", "application/vnd.openxmlformats-officedocument.presentationml.slide+xml"),
            ("ppt/slides/slide2.xml", "application/vnd.openxmlformats-officedocument.presentationml.slide+xml"),
            ("ppt/slides/slide3.xml", "application/vnd.openxmlformats-officedocument.presentationml.slide+xml"),
            ("ppt/notesSlides/notesSlide1.xml", "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"),
        ])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "ppt/presentation.xml")])),
        ("ppt/presentation.xml", presentation),
        ("ppt/_rels/presentation.xml.rels", rels([("rId2", "slide", "slides/slide3.xml"), ("rId3", "slide", "slides/slide1.xml"), ("rId4", "slide", "slides/slide2.xml")])),
        ("ppt/slides/slide1.xml", slide1),
        ("ppt/slides/slide2.xml", slide2),
        ("ppt/slides/slide3.xml", slide3),
        ("ppt/slides/_rels/slide3.xml.rels", rels([("rId8", "notesSlide", "../notesSlides/notesSlide1.xml")])),
        ("ppt/notesSlides/notesSlide1.xml", notes),
    ]))


def xlsx_fixtures():
    workbook = xml('<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Revenue" sheetId="1" r:id="rId1"/><sheet name="Empty" sheetId="2" r:id="rId2"/></sheets></workbook>')
    strings = ["Item", "Amount", "Note", "Subscriptions", "Plain", "Consulting", "He said \"hi\", twice", "line one\nline two", "Only"]
    sst = xml('<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="%d" uniqueCount="%d">' % (len(strings), len(strings)) + "".join(
        f'<si><t xml:space="preserve">{text}</t></si>' for text in strings) + "</sst>")
    # 46029 is 7 January 2026 in the 1900 date system. Cell B6 carries the date style.
    revenue = xml('''<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row>
<row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2"><v>1250.5</v></c><c r="C2" t="s"><v>4</v></c></row>
<row r="3"><c r="A3" t="s"><v>5</v></c><c r="B3"><v>700</v></c></row>
<row r="4"><c r="A4" t="s"><v>6</v></c><c r="B4" t="b"><v>1</v></c></row>
<row r="5"><c r="B5"><f>1/0</f><v>#DIV/0!</v></c></row>
<row r="6"><c r="B6" s="1"><v>46029</v></c></row>
<row r="7"><c r="C7" t="s"><v>7</v></c></row>
</sheetData></worksheet>''')
    empty = xml('<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>8</v></c></row></sheetData></worksheet>')
    styles = xml('''<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="0"/><fonts count="1"><font/></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs></styleSheet>''')
    write("budget.xlsx", ooxml([
        ("[Content_Types].xml", content_types([
            ("xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"),
            ("xl/worksheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"),
            ("xl/worksheets/sheet2.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"),
            ("xl/sharedStrings.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"),
            ("xl/styles.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"),
        ])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels([("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "worksheet", "worksheets/sheet2.xml"), ("rId3", "sharedStrings", "sharedStrings.xml"), ("rId4", "styles", "styles.xml")])),
        ("xl/worksheets/sheet1.xml", revenue),
        ("xl/worksheets/sheet2.xml", empty),
        ("xl/sharedStrings.xml", sst),
        ("xl/styles.xml", styles),
    ]))


def ods_fixtures():
    def table(name, rows):
        return f'<table:table table:name="{name}">' + "".join(
            "<table:table-row>" + "".join(f"<table:table-cell {attrs}><text:p>{text}</text:p></table:table-cell>" for attrs, text in row) + "</table:table-row>" for row in rows
        ) + "</table:table>"
    string = 'office:value-type="string"'
    plan = table("Plan", [
        [(string, "Task"), (string, "Days")],
        [(string, "Design"), ('office:value-type="float" office:value="3.5"', "3.5")],
        [(string, "Done"), ('office:value-type="boolean" office:boolean-value="true"', "TRUE")],
        [(string, "Start"), ('office:value-type="date" office:date-value="2026-02-03"', "2026-02-03")],
        [(string, "Total"), ('table:formula="of:=[.B2]*2" office:value-type="float" office:value="7"', "7")],
        [(string, "Note, with comma"), ('office:value-type="float" office:value="0.5"', "0.5")],
    ])
    spare = table("Spare", [[('office:value-type="string"', "Only"), ("", "")]])
    content = xml(f'''<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet>{plan}{spare}</office:spreadsheet></office:body></office:document-content>''')
    manifest = xml('<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:version="1.2" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>')
    # The mimetype part must come first and be stored uncompressed.
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        archive.writestr(zipfile.ZipInfo("mimetype", date_time=FIXED_TIME), b"application/vnd.oasis.opendocument.spreadsheet", compress_type=zipfile.ZIP_STORED)
        archive.writestr(zipfile.ZipInfo("META-INF/manifest.xml", date_time=FIXED_TIME), manifest, compress_type=zipfile.ZIP_DEFLATED)
        archive.writestr(zipfile.ZipInfo("content.xml", date_time=FIXED_TIME), content, compress_type=zipfile.ZIP_DEFLATED)
    write("plan.ods", buffer.getvalue())


# ---------------------------------------------------------------- XLS (BIFF8 inside an OLE2 compound file)

def record(kind, data=b""):
    return struct.pack("<HH", kind, len(data)) + data


def cfb(stream_name, data):
    """A version-3 compound file with one stream of at least one sector."""
    sectors = max(1, (len(data) + 511) // 512)
    directory_sector, fat_sector = sectors, sectors + 1
    fat = [index + 1 for index in range(sectors - 1)] + [0xFFFFFFFE, 0xFFFFFFFE, 0xFFFFFFFD]
    fat += [0xFFFFFFFF] * (128 - len(fat))

    def entry(name, kind, child, start, size):
        raw = name.encode("utf-16-le") + b"\x00\x00"
        out = bytearray(128)
        out[: len(raw)] = raw
        struct.pack_into("<H", out, 64, len(raw))
        out[66], out[67] = kind, 1
        struct.pack_into("<III", out, 68, 0xFFFFFFFF, 0xFFFFFFFF, child)
        struct.pack_into("<II", out, 116, start, size)
        return bytes(out)

    directory = entry("Root Entry", 5, 1, 0xFFFFFFFE, 0) + entry(stream_name, 2, 0xFFFFFFFF, 0, len(data)) + bytes(256)
    header = bytearray(512)
    header[:8] = bytes.fromhex("d0cf11e0a1b11ae1")
    struct.pack_into("<HHHHHH", header, 24, 0x003E, 0x0003, 0xFFFE, 9, 6, 0)
    struct.pack_into("<IIIIIIIII", header, 40, 0, 1, directory_sector, 0, 4096, 0xFFFFFFFE, 0, 0xFFFFFFFE, 0)
    for index in range(109):
        struct.pack_into("<I", header, 76 + 4 * index, fat_sector if index == 0 else 0xFFFFFFFF)
    return bytes(header) + data.ljust(sectors * 512, b"\x00") + directory + b"".join(struct.pack("<I", value) for value in fat)


def xls_fixture():
    strings = ["Item", "Amount", "Rent", "Deposit", "Paid", 'Note, "quoted"', "Café", "Only"]
    sheet_bof = record(0x0809, struct.pack("<HHHH", 0x0600, 0x0010, 0x0DBB, 0x07CC))

    def sst():
        # cstTotal, cstUnique, then each string as cch, flags (0x01 = UTF-16), UTF-16BE.
        body = struct.pack("<II", len(strings), len(strings))
        body += b"".join(struct.pack("<HB", len(text), 1) + text.encode("utf-16-le") for text in strings)
        return record(0x00FC, body)

    def label(row, column, index):
        return record(0x00FD, struct.pack("<HHHI", row, column, 0, index))  # LabelSst

    def number(row, column, value, xf=0):
        return record(0x0203, struct.pack("<HHHd", row, column, xf, value))

    def rk(row, column, integer):
        return record(0x027E, struct.pack("<HHHI", row, column, 0, (integer << 2) | 2))  # integer RK

    def bool_err(row, column, value, is_error):
        return record(0x0205, struct.pack("<HHHBB", row, column, 0, value, is_error))

    def boundsheet(position, name):
        # lbPlyPos, visibility, sheet type, then the name as cch, flags (0 = compressed), bytes.
        return record(0x0085, struct.pack("<IBB", position, 0, 0) + struct.pack("<BB", len(name), 0) + name.encode("ascii"))

    ledger = sheet_bof + record(0x0200, struct.pack("<IIHHH", 0, 8, 0, 2, 0))  # Dimensions
    ledger += label(0, 0, 0) + label(0, 1, 1)  # Item, Amount
    ledger += label(1, 0, 2) + number(1, 1, 1250.5)  # Rent 1250.5
    ledger += label(2, 0, 3) + rk(2, 1, 700)  # Deposit 700
    ledger += label(3, 0, 4) + bool_err(3, 1, 1, 0)  # Paid TRUE
    ledger += bool_err(4, 1, 0x07, 1)  # #DIV/0!
    ledger += number(5, 1, 46029, xf=1)  # 7 January 2026, date style
    ledger += label(6, 0, 5) + label(7, 0, 6)  # quoted note, Café
    ledger += record(0x000A)  # EOF
    summary = sheet_bof + label(0, 0, 7) + record(0x000A)

    xf = lambda fmt: record(0x00E0, struct.pack("<HHH", 0, fmt, 0xFFF5) + bytes([0x20, 0, 0, 0]) + bytes(7) + bytes([0x01, 0, 0x01]))
    globals_ = record(0x0809, struct.pack("<HHHH", 0x0600, 0x0005, 0x0DBB, 0x07CC))
    globals_ += record(0x0042, struct.pack("<H", 1200))  # BIFF8 Unicode code page
    globals_ += xf(0) + xf(14)  # XF 0: General; XF 1: built-in date format mm-dd-yy
    # lbPlyPos is an absolute offset into the workbook stream, so sizes come first.
    header_size = len(globals_) + len(boundsheet(0, "Ledger")) + len(boundsheet(0, "Summary")) + len(sst()) + len(record(0x000A))
    ledger_start = header_size
    summary_start = ledger_start + len(ledger)
    stream = globals_ + boundsheet(ledger_start, "Ledger") + boundsheet(summary_start, "Summary") + sst() + record(0x000A) + ledger + summary
    # Streams under 4096 bytes live in the compound file's mini stream; pad with an
    # unassigned record so the stream occupies whole sectors of the regular FAT instead.
    stream += record(0x7777, bytes(max(0, 4096 - len(stream) - 4)))
    write("ledger.xls", cfb("Workbook", stream))


# ---------------------------------------------------------------- CSV and images

def csv_fixtures():
    write("quotes.csv", b"\xef\xbb\xbfRegion,Q1,Q2\r\nNorth,\"1,250\",10\r\nSouth,\"say \"\"hi\"\"\",20\r\nEast,\"two\r\nlines\",30\r\n")
    write("legacy.csv", b"Name,City\r\nJos\xe9,Lisbon\r\nZo\xeb,Brussels\r\n")
    write("utf16.csv", "Name,Q1\nNorth,10\n".encode("utf-16"))  # Python's utf-16 writes a BOM
    write("notes.tsv", b"Region\tQ1\nNorth\t10\n")


def png(width, height, pixels):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + bytes(pixels[row * width:(row + 1) * width]) for row in range(height))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def image_fixtures():
    write("dot.png", png(3, 2, [0, 90, 180, 255, 45, 135]))
    # A single GIF87a image with a two-colour global palette.
    write("dot.gif", bytes.fromhex("47494638376101000100800000000000ffffff2c00000000010001000002024401003b"))
    # 24-bit uncompressed BMP, 2x2, bottom-up rows padded to four bytes.
    # BITMAPFILEHEADER (14 bytes) then BITMAPINFOHEADER (40 bytes).
    header = struct.pack("<2sIHHIIiiHHIIiiII", b"BM", 54 + 16, 0, 0, 54, 40, 2, 2, 1, 24, 0, 16, 2835, 2835, 0, 0)
    write("dot.bmp", header + bytes([0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0]))
    # 8-bit greyscale TIFF, little-endian, one uncompressed strip.
    pixels = bytes([10, 60, 110, 160, 60, 110])
    entries = [
        (256, 3, 1, 3), (257, 3, 1, 2), (258, 3, 1, 8), (259, 3, 1, 1), (262, 3, 1, 1),
        (273, 4, 1, 8 + 2 + 12 * 9 + 4), (277, 3, 1, 1), (278, 3, 1, 2), (279, 4, 1, len(pixels)),
    ]
    ifd = struct.pack("<H", len(entries)) + b"".join(struct.pack("<HHII", tag, kind, count, value) for tag, kind, count, value in entries) + struct.pack("<I", 0)
    write("dot.tif", b"II*\x00" + struct.pack("<I", 8) + ifd + pixels)


def main():
    pdf_fixtures()
    docx_fixtures()
    pptx_fixtures()
    xlsx_fixtures()
    ods_fixtures()
    xls_fixture()
    csv_fixtures()
    image_fixtures()
    return 0


if __name__ == "__main__":
    sys.exit(main())
