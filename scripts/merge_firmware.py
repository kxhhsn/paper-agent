#!/usr/bin/env python3
"""Put a built firmware into one file that is written to address 0.

Run it after `pio run -d firmware`. The addresses come from PlatformIO's own
build data, so the file holds exactly what `pio run -t upload` would write.
Blank space is filled with 0xFF, which Paper Agent recognises and skips.

    python scripts/merge_firmware.py papers3 dist/paper-agent-papers3.bin
    python scripts/merge_firmware.py m5paper dist/paper-agent-m5paper.bin
"""
from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess
import sys

FIRMWARE = Path(__file__).resolve().parent.parent / 'firmware'


def merge(images: list[tuple[int, bytes]]) -> bytes:
    merged = bytearray()
    for offset, data in sorted(images):
        if offset < len(merged):
            raise ValueError(f'images overlap at {offset:#x}')
        merged += b'\xff' * (offset - len(merged)) + data
    return bytes(merged)


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    environment, output = sys.argv[1], Path(sys.argv[2])
    pio = shutil.which('pio') or shutil.which('platformio')
    if not pio:
        print('PlatformIO (pio) was not found.', file=sys.stderr)
        return 1
    answer = subprocess.run([pio, 'project', 'metadata', '-d', str(FIRMWARE), '-e', environment, '--json-output'],
                            check=True, capture_output=True, text=True)
    data = json.loads(answer.stdout)[environment]
    parts = [(item['offset'], Path(item['path'])) for item in data['extra']['flash_images']]
    parts.append((data['extra']['application_offset'], Path(data['prog_path']).with_suffix('.bin')))
    missing = [str(path) for _, path in parts if not path.is_file()]
    if missing:
        print('Build the firmware first. Missing: ' + ', '.join(missing), file=sys.stderr)
        return 1
    merged = merge([(int(str(offset), 0), path.read_bytes()) for offset, path in parts])
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_bytes(merged)
    print(f'{output}: {len(merged)} bytes')
    return 0


if __name__ == '__main__':
    sys.exit(main())
