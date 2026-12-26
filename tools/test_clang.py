#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Clang accepts mrt-js/glue/mrt_js.cpp.

The release wheel, macOS and Android are built with Clang, the daily builds on Linux with GCC, which
accepts some code that Clang refuses. This only checks the code (-fsyntax-only) and compiles nothing.
The files of glue/xpath are not checked: they rarely change, and take over a minute of processor time.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
GLUE = ROOT / 'mrt-js/glue'
# the release wheel's version first: one that is older than the system's C++ library fails in its headers
CLANG = os.environ.get('CLANGXX') or shutil.which('clang++-18') or shutil.which('clang++')
# as in mrt-js/build.rs, without the warnings
OPTIONS = ['-std=gnu++20', '-O2', '-fPIC', '-fno-exceptions', '-fno-rtti', '-w', '-fsyntax-only']


def engine():
    """The engine's object directory, from the environment or, as Cargo does, from .cargo/config.toml"""
    config = ROOT / '.cargo/config.toml'
    settings = tomllib.loads(config.read_text()).get('env', {}) if config.is_file() else {}
    for source in (os.environ, settings):
        for key in ('MRT_JS_OBJDIR', 'JS'):
            if source.get(key):
                return Path(source[key])
    return None


@unittest.skipUnless(sys.platform == 'linux', 'only Linux builds with another compiler')
@unittest.skipUnless(CLANG, 'needs clang++-18 or clang++ (or CLANGXX)')
class Clang(unittest.TestCase):
    def test_glue(self):
        obj = engine()
        if obj is None:
            self.skipTest('needs the engine built from source (MRT_JS_OBJDIR)')
        done = subprocess.run([CLANG, *OPTIONS, '-isystem', obj / 'dist/include',
                               '-include', obj / 'js/src/js-confdefs.h', f'-I{GLUE}',
                               '-iquote', ROOT / 'vendor/zlib-headers', GLUE / 'mrt_js.cpp'],
                              capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr[:8000])


if __name__ == '__main__':
    unittest.main()
