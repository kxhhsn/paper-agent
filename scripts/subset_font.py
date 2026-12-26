#!/usr/bin/env python3
"""The simplified Chinese part of a Noto Sans CJK collection, as a small font of its own:
scripts/subset_font.py <NotoSansCJK-….ttc> <NotoSansSC-….otf>

Computers without a desktop have no Chinese font, so their package brings one.
Needs fonttools."""
import sys

from fontTools import subset
from fontTools.ttLib import TTCollection

# Latin, Greek, Cyrillic, signs, kana, the common Chinese characters and full-width forms.
WANTED = [(0x20, 0x52f), (0x1e00, 0x1eff), (0x2000, 0x27bf), (0x2e80, 0x33ff), (0x4e00, 0x9fff), (0xf900, 0xfaff), (0xfe30, 0xfe4f),
          (0xff00, 0xffef)]

source, target = sys.argv[1:]
fonts = TTCollection(source, lazy=True).fonts
font = next(f for f in fonts if f['name'].getDebugName(1) == 'Noto Sans CJK SC' or f['name'].getDebugName(16) == 'Noto Sans CJK SC')
options = subset.Options(layout_features=[], name_IDs=['*'], notdef_outline=True, hinting=True, desubroutinize=False)
cutter = subset.Subsetter(options)
cutter.populate(unicodes=[code for first, last in WANTED for code in range(first, last + 1)])
cutter.subset(font)
font.save(target)
