#!/usr/bin/env python3
"""Collect the licences of all libraries that end up in the program.

    python scripts/licenses.py THIRD-PARTY-LICENSES.txt [target]
"""
from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys

NAMES = ('license', 'licence', 'copying', 'copyright', 'notice', 'unlicense')


def main() -> int:
    if len(sys.argv) not in (2, 3):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    root = Path(__file__).resolve().parent.parent
    about = subprocess.run(['rustc', '-vV'], check=True, capture_output=True, text=True).stdout
    host = next(line.split()[1] for line in about.splitlines() if line.startswith('host:'))
    target = sys.argv[2] if len(sys.argv) == 3 else host
    answer = subprocess.run(['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', target],
                            cwd=root, check=True, capture_output=True)
    data = json.loads(answer.stdout)
    own = data['resolve']['root']
    # Libraries for building and testing are not part of the program.
    nodes = {node['id']: node for node in data['resolve']['nodes']}
    used, waiting = set(), [own]
    while waiting:
        node = waiting.pop()
        if node in used:
            continue
        used.add(node)
        waiting += [dep['pkg'] for dep in nodes[node]['deps'] if any(kind['kind'] is None for kind in dep['dep_kinds'])]
    packages = sorted((p for p in data['packages'] if p['id'] in used and p['id'] != own), key=lambda p: (p['name'], p['version']))
    texts: dict[str, list[str]] = {}
    lines = ['Paper Agent contains the following libraries. Their licence texts are below.', '']
    for package in packages:
        label = f"{package['name']} {package['version']}"
        lines.append(f"{label}  ({package['license'] or 'see text'})  {package['repository'] or ''}".rstrip())
        folder = Path(package['manifest_path']).parent
        for file in sorted(folder.iterdir()):
            if file.is_file() and file.name.lower().startswith(NAMES):
                texts.setdefault(file.read_text('utf-8', 'replace').strip(), []).append(label)
    for text, labels in texts.items():
        lines += ['', '=' * 80, ', '.join(dict.fromkeys(labels)), '=' * 80, '', text]
    Path(sys.argv[1]).write_text('\n'.join(lines) + '\n', 'utf-8')
    print(f'{len(packages)} libraries, {len(texts)} texts')
    return 0


if __name__ == '__main__':
    sys.exit(main())
