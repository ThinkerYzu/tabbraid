#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""The wheel has every file of this repository that its Python code loads.

tools/build-wheel.py copies a fixed list of files. A module missing there breaks only
the installed package: the same code runs from a checkout, where all files are present.
"""
import ast
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
# Loaded only for measurements that an environment variable turns on. Not for users of the wheel.
MEASUREMENT = {'mrt_phone', 'input_actions', 'background_driver', 'proc_uss'}


def packaged_files():
    """Return FILES of build-wheel.py without running it: it needs a built engine."""
    for node in ast.parse((ROOT / 'tools/build-wheel.py').read_text()).body:
        if isinstance(node, ast.Assign) and node.targets[0].id == 'FILES':
            return set(ast.literal_eval(node.value))
    raise AssertionError('tools/build-wheel.py has no FILES')


def imported_modules(tree):
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            yield from (alias.name.split('.')[0] for alias in node.names)
        elif isinstance(node, ast.ImportFrom) and node.module:
            yield node.module.split('.')[0]


class WheelFiles(unittest.TestCase):
    def setUp(self):
        self.files = packaged_files()
        self.sources = {name: (ROOT / name).read_text() for name in self.files if name.endswith('.py')}

    def test_modules(self):
        ours = {path.stem: f'{folder}/{path.name}' for folder in ('bench', 'tools')
                for path in (ROOT / folder).glob('*.py')}
        missing = {f'{ours[module]} (imported by {name})' for name, text in self.sources.items()
                   for module in imported_modules(ast.parse(text))
                   if module in ours and module not in MEASUREMENT and ours[module] not in self.files}
        self.assertFalse(missing, 'add these to FILES in tools/build-wheel.py')

    def test_scripts_and_pages(self):
        packaged = {Path(name).name for name in self.files}
        present = {path.name for folder in ('bench', 'bench/http-viewer', 'mrt-js/glue')
                   for suffix in ('js', 'html') for path in (ROOT / folder).glob(f'*.{suffix}')}
        missing = {f'{found} (named in {name})' for name, text in self.sources.items()
                   for found in re.findall(r'''["']([\w-]+\.(?:js|html))["']''', text)
                   if found in present and found not in packaged}
        self.assertFalse(missing, 'add these to FILES in tools/build-wheel.py')


if __name__ == '__main__':
    unittest.main()
